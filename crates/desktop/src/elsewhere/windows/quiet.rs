//! The sound other programs play, for [`super::super::quiet`] ([`Sound`]): each program's own volume, as Windows'
//! volume mixer shows it, lowered and put back ([`Others`]), and what plays through the system's media
//! controls (a browser's video, a music player), paused and played again.
//!
//! Only what plays as the user begins is touched, and never this program's own sound: its clicks say when
//! it listens. A volume somebody else moved meanwhile is theirs again and is left where they put it.
//! Windows remembers a program's volume, so one that was lowered is written down first
//! ([`Sound::kept`]) and can be put back by a program that starts after one that ended badly ([`mend`]):
//! only where it still stands as a lowering leaves it ([`left_low`]), never one the user put elsewhere since.
//!
//! The interfaces are COM's and the Windows Runtime's, called by hand ([`super::com`]). A place in a table
//! is its place in `mmdeviceapi.h`, `audiopolicy.h`, `audioclient.h` and `windows.media.control.h`.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use super::super::quiet::{LOW, Sound};
use super::com::{ANY_THREAD, CoInitializeEx, CoTaskMemFree, CoUninitialize, Com, Guid, Raw};
use super::wide;

/// An object wherever it lives (`CLSCTX_ALL`).
const ANYWHERE: u32 = 0x17;
/// What plays sound, not what records it (`eRender`).
const PLAYS: i32 = 0;
/// Devices that are there and switched on (`DEVICE_STATE_ACTIVE`).
const ACTIVE: u32 = 1;
/// A program that plays right now (`AudioSessionStateActive`).
const PLAYING: i32 = 1;
/// What the media controls say of something that plays, changes, or is paused
/// (`GlobalSystemMediaTransportControlsSessionPlaybackStatus`).
const MEDIA_PLAYS: i32 = 4;
const MEDIA_CHANGES: i32 = 2;
const MEDIA_PAUSED: i32 = 5;
/// An asking of the Windows Runtime's that goes on, and one that is done (`AsyncStatus`).
const GOES_ON: i32 = 0;
const DONE: i32 = 1;
/// How long the media controls have to say what plays.
const ANSWER: Duration = Duration::from_millis(400);
/// No more devices, programs or players than this are looked at.
const MOST: i32 = 64;
/// A volume that is this far from where it was put was moved by somebody else.
const MOVED: f32 = 0.02;

/// The class that lists the devices sound is played on (`CLSID_MMDeviceEnumerator`).
static DEVICES: Guid = Guid(0xBCDE_0395, 0xE52F, 0x467C, [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E]);
/// What it is asked through (`IID_IMMDeviceEnumerator`).
static LISTS: Guid = Guid(0xA956_64D2, 0x9614, 0x4F35, [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6]);
/// The programs that play on a device (`IID_IAudioSessionManager2`).
static PROGRAMS: Guid = Guid(0x77AA_99A0, 0x1BD6, 0x484F, [0x8B, 0xC7, 0x2C, 0x65, 0x4C, 0x9A, 0x9B, 0x6F]);
/// What one of them says of itself (`IID_IAudioSessionControl2`).
static PROGRAM: Guid = Guid(0xBFB7_FF88, 0x7239, 0x4FC9, [0x8F, 0xA2, 0x07, 0xC9, 0x50, 0xBE, 0x9C, 0x6D]);
/// Its volume (`IID_ISimpleAudioVolume`).
static VOLUME: Guid = Guid(0x87CE_5498, 0x68D6, 0x44E5, [0x92, 0x15, 0x6D, 0xA4, 0x7E, 0xF8, 0x83, 0xD8]);
/// What the media controls are asked through
/// (`IID_IGlobalSystemMediaTransportControlsSessionManagerStatics`).
static MEDIA: Guid = Guid(0x2050_C4EE, 0x11A0, 0x57DE, [0xAE, 0xD7, 0xC9, 0x7C, 0x70, 0x33, 0x82, 0x45]);
/// How an asking of the Windows Runtime's stands (`IID_IAsyncInfo`).
static ASKING: Guid = Guid(0x0000_0036, 0x0000, 0x0000, [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);

#[link(name = "runtimeobject")]
unsafe extern "system" {
    fn RoGetActivationFactory(class: Raw, interface: *const Guid, factory: *mut Raw) -> i32;
    fn WindowsCreateString(text: *const u16, length: u32, string: *mut Raw) -> i32;
    fn WindowsDeleteString(string: Raw) -> i32;
}

/// `IMMDeviceEnumerator::EnumAudioEndpoints`.
type Endpoints = unsafe extern "system" fn(Raw, i32, u32, *mut Raw) -> i32;
/// `IMMDevice::Activate`.
type Activate = unsafe extern "system" fn(Raw, *const Guid, u32, *mut c_void, *mut Raw) -> i32;
/// `IAudioSessionControl2::GetSessionIdentifier`.
type Named = unsafe extern "system" fn(Raw, *mut *mut u16) -> i32;
/// `ISimpleAudioVolume::SetMasterVolume`.
type SetVolume = unsafe extern "system" fn(Raw, f32, *const Guid) -> i32;
/// `ISimpleAudioVolume::GetMasterVolume`.
type GetVolume = unsafe extern "system" fn(Raw, *mut f32) -> i32;

/// Runs `work` with COM started on this thread, and ends it after.
fn with_com(work: impl FnOnce()) {
    // SAFETY: COM is started for this thread and ended on it, after `work` let go of everything it held.
    unsafe {
        if CoInitializeEx(null_mut(), ANY_THREAD) < 0 {
            return;
        }
        work();
        CoUninitialize();
    }
}

/// Calls `each` with every program that has sound on a device that plays: what it says of itself, and its
/// volume.
fn every(mut each: impl FnMut(&Com, Com)) {
    let Some(devices) = Com::new(&DEVICES, ANYWHERE, &LISTS) else { return };
    let mut list = null_mut();
    // SAFETY: `EnumAudioEndpoints`, which hands out a list.
    let result = unsafe { devices.method::<Endpoints>(3)(devices.raw(), PLAYS, ACTIVE, &raw mut list) };
    let Some(list) = Com::got(result, list) else { return };
    // `GetCount` and `Item`.
    for index in 0..list.tells(3).unwrap_or_default().min(MOST) {
        let Some(device) = list.nth(4, index) else { continue };
        let mut programs = null_mut();
        // SAFETY: `Activate`, asked for the interface this goes on to use, with nothing to start it with.
        let result = unsafe {
            device.method::<Activate>(3)(device.raw(), &raw const PROGRAMS, ANYWHERE, null_mut(), &raw mut programs)
        };
        // `GetSessionEnumerator`, then its `GetCount` and `GetSession`.
        let Some(programs) = Com::got(result, programs).and_then(|programs| programs.hands(5)) else { continue };
        for index in 0..programs.tells(3).unwrap_or_default().min(MOST) {
            let Some(program) = programs.nth(4, index) else { continue };
            if let (Some(says), Some(volume)) = (program.asked(&PROGRAM), program.asked(&VOLUME)) {
                each(&says, volume);
            }
        }
    }
}

/// The name Windows remembers a program's volume by.
fn name_of(program: &Com) -> String {
    let mut name = null_mut();
    // SAFETY: `GetSessionIdentifier`, whose text ends with a zero, is read up to it and freed.
    unsafe {
        if program.method::<Named>(12)(program.raw(), &raw mut name) < 0 || name.is_null() {
            return String::new();
        }
        let length = (0..2048).find(|at| *name.add(*at) == 0).unwrap_or(2048);
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, length));
        CoTaskMemFree(name.cast());
        text
    }
}

/// How loud `volume` is, from 0 to 1.
fn level_of(volume: &Com) -> Option<f32> {
    let mut level = 0.0;
    // SAFETY: `GetMasterVolume`, into a number of ours.
    let told = unsafe { volume.method::<GetVolume>(4)(volume.raw(), &raw mut level) } >= 0;
    told.then_some(level).filter(|level| level.is_finite())
}

/// Puts `volume` at `level`. Returns whether it took it.
fn put(volume: &Com, level: f32) -> bool {
    // SAFETY: `SetMasterVolume`, with nobody named as the one who changed it.
    unsafe { volume.method::<SetVolume>(3)(volume.raw(), level.clamp(0.0, 1.0), null()) >= 0 }
}

/// What plays through the system's media controls.
fn media() -> Vec<Com> {
    let class = wide("Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager");
    let (mut name, mut factory) = (null_mut(), null_mut());
    // SAFETY: a text of the Windows Runtime's made of ours and let go of again; what is handed out is ours.
    let controls = unsafe {
        if WindowsCreateString(class.as_ptr(), (class.len() - 1) as u32, &raw mut name) < 0 {
            return Vec::new();
        }
        let result = RoGetActivationFactory(name, &raw const MEDIA, &raw mut factory);
        WindowsDeleteString(name);
        Com::got(result, factory)
    };
    // `RequestAsync`, then the manager's `GetSessions`: a list with `get_Size` and `GetAt`.
    let list = controls.and_then(|controls| controls.hands(6)).and_then(|asking| done(&asking));
    let Some(list) = list.and_then(|manager| manager.hands(7)) else { return Vec::new() };
    (0..list.tells(7).unwrap_or_default().min(MOST)).filter_map(|index| list.nth(6, index)).collect()
}

/// What an asking of the Windows Runtime's gives once it is done; nothing when that takes too long.
fn done(asking: &Com) -> Option<Com> {
    let (stands, start) = (asking.asked(&ASKING)?, Instant::now());
    loop {
        // `get_Status`, and `GetResults` once it is done.
        match stands.tells(7)? {
            GOES_ON if start.elapsed() < ANSWER => thread::sleep(Duration::from_millis(5)),
            DONE => return asking.hands(8),
            _ => return None,
        }
    }
}

/// How something of the media controls stands: `GetPlaybackInfo` and its `get_PlaybackStatus`.
fn stands(player: &Com) -> Option<i32> {
    player.hands(9)?.tells(7)
}

/// A program that played as the user began to speak.
struct Program {
    volume: Com,
    /// The name Windows remembers its volume by.
    name: String,
    /// How loud it was.
    was: f32,
    /// How loud this put it last.
    put: f32,
}

/// The programs that played as the user began to speak, and what of it was paused. Dropped, everything is
/// as it was.
#[derive(Default)]
pub struct Others {
    programs: Vec<Program>,
    paused: Vec<Com>,
}

impl Sound for Others {
    fn with(work: impl FnOnce()) {
        with_com(work);
    }

    /// The programs that play right now, but for this one and those that are muted.
    fn playing() -> Self {
        let (mut programs, own) = (Vec::new(), std::process::id());
        every(|says, volume| {
            // `GetState` and `GetProcessId`, then the volume's `GetMute`.
            let theirs = says.tells(14).is_some_and(|program| program.cast_unsigned() != own);
            if says.tells(3) != Some(PLAYING) || !theirs || volume.tells(6) != Some(0) {
                return;
            }
            if let Some(was) = level_of(&volume).filter(|was| *was > 0.0) {
                programs.push(Program { name: name_of(says), volume, was, put: was });
            }
        });
        Self { programs, paused: Vec::new() }
    }

    fn kept(&self) -> Vec<(String, f32)> {
        let named = self.programs.iter().filter(|program| !program.name.is_empty());
        named.map(|program| (program.name.clone(), program.was)).collect()
    }

    /// One that is gone, or that somebody else moved since, is let go of.
    fn lower(&mut self, level: f32) {
        self.programs.retain_mut(|program| {
            let untouched = level_of(&program.volume).is_some_and(|now| (now - program.put).abs() <= MOVED);
            if !untouched {
                return false;
            }
            program.put = program.was * level;
            put(&program.volume, program.put)
        });
    }

    /// What plays through the system's media controls.
    fn pause(&mut self) {
        for player in media() {
            // `TryPauseAsync`: whether it did is not waited for.
            if stands(&player) == Some(MEDIA_PLAYS) && player.hands(11).is_some() {
                self.paused.push(player);
            }
        }
    }

    /// Unless somebody stopped it or started it meanwhile.
    fn play(&mut self) {
        for player in self.paused.drain(..) {
            if matches!(stands(&player), Some(MEDIA_PAUSED | MEDIA_CHANGES)) {
                // `TryPlayAsync`.
                drop(player.hands(10));
            }
        }
    }

    fn mend(left: &[(String, f32)]) {
        mend(left);
    }
}

impl Drop for Others {
    fn drop(&mut self) {
        self.lower(1.0);
        self.play();
    }
}

/// Puts the programs named in `left` back at how loud they were: what a program that ended badly left
/// lowered, and only where it still stands that way.
fn mend(left: &[(String, f32)]) {
    every(|says, volume| {
        let name = name_of(says);
        let known = left.iter().find(|(known, _)| !name.is_empty() && *known == name);
        if let Some((_, was)) = known
            && level_of(&volume).is_some_and(|now| left_low(now, *was))
        {
            put(&volume, *was);
        }
    });
}

/// Whether a volume that stands at `now` can be what lowering one that was at `was` left behind: below
/// where it was, and no lower than a lowering goes. Anywhere else the user put it since, and it is theirs.
fn left_low(now: f32, was: f32) -> bool {
    now < was && now >= was * LOW - MOVED
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_what_plays_changes_nothing() {
        with_com(|| {
            let mut others = Others::playing();
            let before: Vec<f32> = others.programs.iter().filter_map(|program| level_of(&program.volume)).collect();
            assert!(others.programs.iter().all(|program| program.was > 0.0 && program.was <= 1.0));
            assert!(others.kept().len() <= others.programs.len());
            // At all of what it was, every volume is where it stood.
            others.lower(1.0);
            let after: Vec<f32> = others.programs.iter().filter_map(|program| level_of(&program.volume)).collect();
            assert_eq!(before, after);
            // And nothing is mended that nobody wrote down.
            mend(&[]);
        });
    }

    #[test]
    fn only_what_a_lowering_left_is_put_back() {
        // Where a dictation holds it, and anywhere on the way down or back.
        assert!(left_low(0.2, 1.0) && left_low(0.6, 1.0) && left_low(0.99, 1.0));
        assert!(left_low(0.1, 0.5) && left_low(0.09, 0.5), "a hair under counts: volumes are not exact");
        // Where it was, or louder: there is nothing to put back.
        assert!(!left_low(1.0, 1.0) && !left_low(0.8, 0.5));
        // Lower than a lowering goes: the user turned it down, or off.
        assert!(!left_low(0.05, 1.0) && !left_low(0.0, 1.0) && !left_low(0.0, 0.5));
    }

    #[test]
    fn the_media_controls_answer_in_time() {
        with_com(|| {
            let start = Instant::now();
            let players = media();
            assert!(start.elapsed() < ANSWER + Duration::from_secs(1), "{:?}", start.elapsed());
            assert!(players.len() <= MOST as usize);
        });
    }

    /// Says how what the media controls know of stands (4 plays, 5 is paused), and changes nothing.
    #[test]
    #[ignore = "says what plays on this computer"]
    fn live_what_the_media_controls_hold() {
        with_com(|| println!("the media controls hold {:?}", media().iter().map(stands).collect::<Vec<_>>()));
    }

    /// Says what plays on this computer, lowers it for a second and puts it back; with `ATROXABOT_PAUSE`
    /// set, what the media controls play is paused for that second too.
    #[test]
    #[ignore = "lowers what plays on this computer for a second"]
    fn live_other_sound_is_lowered_and_comes_back() {
        with_com(|| {
            let mut others = Others::playing();
            let was: Vec<f32> = others.programs.iter().map(|program| program.was).collect();
            println!("{} programs play: {:?}", was.len(), others.kept());
            println!("the media controls hold {:?}", media().iter().map(stands).collect::<Vec<_>>());
            if std::env::var_os("ATROXABOT_PAUSE").is_some() {
                others.pause();
                println!("{} paused", others.paused.len());
            }
            others.lower(0.2);
            let low: Vec<f32> = others.programs.iter().filter_map(|program| level_of(&program.volume)).collect();
            assert!(low.iter().zip(&was).all(|(low, was)| (low - was * 0.2).abs() < MOVED), "{low:?} of {was:?}");
            thread::sleep(Duration::from_secs(1));
            others.play();
            others.lower(1.0);
            let back: Vec<f32> = others.programs.iter().filter_map(|program| level_of(&program.volume)).collect();
            assert!(back.iter().zip(&was).all(|(back, was)| (back - was).abs() < MOVED), "{back:?} of {was:?}");
            // Lowered and written down, they are put back by name too, as after a program that ended badly.
            // What has no name is put back as this is dropped.
            let left = others.kept();
            others.lower(0.2);
            mend(&left);
            for program in others.programs.iter().filter(|program| !program.name.is_empty()) {
                let back = level_of(&program.volume).expect("a volume");
                assert!((back - program.was).abs() < MOVED, "{} is at {back} of {}", program.name, program.was);
            }
        });
    }
}
