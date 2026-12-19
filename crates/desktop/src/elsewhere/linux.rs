//! Linux: a command that any desktop can bind a key to, heard on a socket; and under X11 the keys taken from
//! the server, a see-through window for the picture and Ctrl+V typed through XTEST, all with `x11rb`.
//!
//! On Wayland no program may watch the keys, type into another or float over the others: there the command
//! is all there is ([`Desk::trouble`] says so), and the words are typed by `wtype` where the desktop lets it.
//!
//! The keys and the picture live on a thread of their own, which waits for the server. It shares its
//! connection with the [`Desk`], which wakes it with a message to a window made for that.

use std::borrow::Cow;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use arboard::SetExtLinux;
use atroxabot_core::Config;
use atroxabot_core::speech::{Before, Speech, placed};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::platform::scancode::PhysicalKeyExtScancode;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::cookie::VoidCookie;
use x11rb::errors::{ConnectionError, ReplyError, ReplyOrIdError};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    self, Atom, AtomEnum, ClientMessageEvent, ClipOrdering, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _,
    CreateGCAux, CreateWindowAux, EventMask, GrabMode, ImageFormat, ImageOrder, KeyPressEvent, Keycode, ModMask,
    StackMode, Timestamp, VisualClass, Window, WindowClass,
};
use x11rb::protocol::xtest::{self, ConnectionExt as _};
use x11rb::protocol::{ErrorKind, Event};
use x11rb::rust_connection::RustConnection;

use super::chord::{Chord, Mods, Pressed};
use super::{Pasted, Picture, Screen};
use crate::log;

/// The socket the command is heard on, in the folder the session keeps for what runs.
const SOCKET: &str = "atroxabot-dictate.sock";
/// The same in the app's own folder, where the session keeps none.
const SOCKET_AT_HOME: &str = "dictate.sock";
/// What the command may say, and what each word asks for.
const WORDS: [(&str, Pressed); 4] =
    [("toggle", Pressed::Toggle), ("start", Pressed::Begin), ("stop", Pressed::End), ("cancel", Pressed::Escape)];
/// The longest line that is read of what the command says, in bytes.
const LONGEST: usize = 64;
/// How long a program that connected has to say its line.
const HEARS: Duration = Duration::from_secs(1);

/// Shift, Ctrl, Alt and the key with the logo, as the server counts them.
const SHIFT: u16 = 1;
const CONTROL: u16 = 4;
const ALT: u16 = 8;
const SUPER: u16 = 64;
/// All of them: what else a key comes with says nothing about who pressed what.
const MODIFIERS: u16 = SHIFT | CONTROL | ALT | SUPER;
/// Caps Lock and Num Lock, either of which may be on: to the server keys with one are other keys.
const LOCKS: [u16; 4] = [0, 2, 16, 2 | 16];
/// Esc, V, and Ctrl and Shift at the left, where they are on most keyboards.
const ESCAPE: Keycode = 9;
const KEY_V: Keycode = 55;
const LEFT_CONTROL: Keycode = 37;
const LEFT_SHIFT: Keycode = 50;
/// What those three type.
const SMALL_V: u32 = 0x76;
const CONTROL_L: u32 = 0xFFE3;
const SHIFT_L: u32 = 0xFFE1;
/// Esc as it is taken: alone.
const ESC: Grab = Grab { code: ESCAPE, mods: 0, says: Pressed::Escape };
/// How long after a key last showed it is down it counts as let go of, unseen, in milliseconds: a held key
/// repeats more often than this.
const FORGOTTEN: u32 = 1_300;
/// How long the desk waits to hear whether its keys could be taken.
const SETTLES: Duration = Duration::from_millis(250);
/// What a request that draws takes besides its pixels, in bytes, generously.
const PUT_IMAGE: usize = 32;
/// The widest and the highest picture: sizes and places are 16 bits on the wire.
const LARGEST: u32 = 0x7FFF;

/// How long the user may still hold keys before the words are pasted with Ctrl+V.
const LET_GO: Duration = Duration::from_millis(1_500);
/// How long a program has to take what is on the clipboard before what was there is put back.
const TAKES: Duration = Duration::from_millis(500);
/// Terminals, where Ctrl+V is a character and Ctrl+Shift+V pastes: parts of the names of their windows'
/// classes, in small letters. One of two letters has to be the whole name.
const TERMINALS: [&str; 16] = [
    "xterm",
    "gnome-terminal",
    "konsole",
    "alacritty",
    "kitty",
    "foot",
    "wezterm",
    "terminator",
    "tilix",
    "xfce4-terminal",
    "st",
    "st-256color",
    "urxvt",
    "ghostty",
    "ptyxis",
    "kgx",
];

/// Said when the words are on the clipboard and could not be typed.
const PRESS: &str = "Copied: press Ctrl+V.";
/// Why no keys are watched on Wayland, and what to do about it.
const ON_WAYLAND: &str = "On Wayland a program may not watch your keys. Bind a key in your desktop's settings to \
                          this command: atroxabot --dictate toggle";
/// The same where no display answers at all.
const NO_DISPLAY: &str = "No display was found to watch your keys on. Bind a key in your desktop's settings to this \
                          command: atroxabot --dictate toggle";

/// Whoever hears what the user pressed or asked for: the thread of the keys and that of the command both do.
type Tell = Arc<Mutex<Box<dyn Fn(Pressed) + Send>>>;

/// What `mutex` guards, also after a thread died with it.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether this is a Wayland session: there nobody watches keys, not even through the X server such a
/// session runs for older programs.
fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty())
        || std::env::var_os("XDG_SESSION_TYPE").is_some_and(|kind| kind == "wayland")
}

/// Where the command is heard.
fn socket() -> Result<PathBuf, String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|folder| folder.is_absolute());
    match runtime {
        Some(folder) => Ok(folder.join(SOCKET)),
        None => Config::dir().map(|folder| folder.join(SOCKET_AT_HOME)).map_err(|e| e.to_string()),
    }
}

/// What a line of the command asks for. Anything but one of the four words asks for nothing.
fn asked(line: &[u8]) -> Option<Pressed> {
    let word = line.split(|byte| *byte == b'\n').next()?.trim_ascii();
    WORDS.iter().find(|(known, _)| known.as_bytes() == word).map(|(_, pressed)| *pressed)
}

/// Reads the one line a program that connected says: what it asks for.
fn hear(mut stream: &UnixStream) -> Option<Pressed> {
    stream.set_read_timeout(Some(HEARS)).ok()?;
    let (mut line, mut length, start) = ([0_u8; LONGEST], 0, Instant::now());
    while length < line.len() && !line[..length].contains(&b'\n') && start.elapsed() < HEARS {
        match stream.read(&mut line[length..]) {
            Ok(0) => break,
            Ok(read) => length += read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    asked(&line[..length])
}

/// The thread of the command: tells what is asked for until it is stopped.
fn listen(listener: &UnixListener, stop: &AtomicBool, tell: &Tell) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match stream {
            Ok(stream) => {
                if let Some(pressed) = hear(&stream) {
                    (*locked(tell))(pressed);
                }
            }
            // Out of files, say: that does not get better by asking again at once.
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// The socket the command is heard on, with the thread that listens. Dropping it takes both away.
struct Heard {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Heard {
    /// Listens at `path` and tells what is asked for there.
    fn at(path: PathBuf, tell: Tell) -> Result<Self, String> {
        // Whoever answers there is another AtroxaBot; a file nobody answers on was left by one that is gone.
        if UnixStream::connect(&path).is_ok() {
            return Err("another AtroxaBot listens for it already".to_owned());
        }
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let started = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).and_then(|()| {
            let thread = thread::Builder::new().name("atroxabot-command".into());
            thread.spawn(move || listen(&listener, &stopped, &tell))
        });
        match started {
            Ok(thread) => Ok(Self { path, stop, thread: Some(thread) }),
            Err(e) => {
                let _ = fs::remove_file(&path);
                Err(e.to_string())
            }
        }
    }
}

impl Drop for Heard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The thread waits for somebody to connect: this is somebody.
        let woken = UnixStream::connect(&self.path).is_ok();
        let _ = fs::remove_file(&self.path);
        if let Some(thread) = self.thread.take().filter(|_| woken) {
            let _ = thread.join();
        }
    }
}

/// Says `word` to whoever listens at `path`.
fn say(path: &Path, word: &str) -> Result<(), String> {
    if WORDS.iter().all(|(known, _)| *known != word) {
        return Err("Say toggle, start, stop or cancel.".to_owned());
    }
    let absent = |_| "AtroxaBot is not running, or no speech model is chosen in it yet.".to_owned();
    let mut stream = UnixStream::connect(path).map_err(absent)?;
    let _ = stream.set_write_timeout(Some(HEARS));
    stream.write_all(format!("{word}\n").as_bytes()).map_err(|e| e.to_string())
}

/// Tells the app that runs to start dictating, to stop, to do whichever it is not doing, or to drop what is
/// said: `start`, `stop`, `toggle` or `cancel`. This is what a key of the desktop is bound to.
pub fn ask(word: &str) -> Result<(), String> {
    say(&socket()?, word)
}

/// A key taken from every program: the server's number for it, the modifiers it comes with, and what it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Grab {
    code: Keycode,
    mods: u16,
    says: Pressed,
}

impl Grab {
    /// The key to take for `chord`. None for keys without one that is no modifier: the server gives no
    /// such keys away, and none are chosen here.
    fn of(chord: Chord, says: Pressed) -> Option<Self> {
        let key = chord.key.filter(|key| Mods::default().with(*key, true) == Mods::default())?;
        Some(Self { code: keycode(key)?, mods: mask(chord.mods), says })
    }
}

/// The server's number for `key`: the kernel's, and eight more.
fn keycode(key: KeyCode) -> Option<Keycode> {
    let kernel = PhysicalKey::Code(key).to_scancode()?;
    Keycode::try_from(kernel.checked_add(8)?).ok()
}

/// `mods` as the server counts them.
fn mask(mods: Mods) -> u16 {
    let held = [(mods.shift, SHIFT), (mods.ctrl, CONTROL), (mods.alt, ALT), (mods.meta, SUPER)];
    held.into_iter().filter(|(down, _)| *down).fold(0, |all, (_, bit)| all | bit)
}

/// Why `chord` could not be taken, for the user.
fn refused(chord: Chord, why: &ReplyError) -> String {
    let taken = matches!(why, ReplyError::X11Error(error) if error.error_kind == ErrorKind::Access);
    if taken {
        format!("Another program already uses {}. Choose other keys.", chord.text())
    } else {
        format!("{} cannot be watched here. Choose other keys.", chord.text())
    }
}

/// The taken keys that are down, with what each said and when it last showed that it is down.
#[derive(Debug, Default)]
struct Held(Vec<(Keycode, Pressed, Timestamp)>);

impl Held {
    /// A key went down at `now`: what to tell of it. Nothing for one that is down already.
    fn down(&mut self, code: Keycode, says: Pressed, now: Timestamp) -> Option<Pressed> {
        if let Some(known) = self.0.iter_mut().find(|(held, ..)| *held == code) {
            // Its way up went unseen, as when the screen was locked meanwhile: this is a new press.
            let again = now.wrapping_sub(known.2) >= FORGOTTEN;
            (known.1, known.2) = (says, now);
            return again.then_some(says);
        }
        self.0.push((code, says, now));
        Some(says)
    }

    /// A key that is down showed so at `now`.
    fn repeats(&mut self, code: Keycode, now: Timestamp) {
        if let Some(known) = self.0.iter_mut().find(|(held, ..)| *held == code) {
            known.2 = now;
        }
    }

    /// A key went up: what to tell of it.
    fn up(&mut self, code: Keycode) -> Option<Pressed> {
        let at = self.0.iter().position(|(held, ..)| *held == code)?;
        let (_, said, _) = self.0.remove(at);
        (said == Pressed::Down).then_some(Pressed::Up)
    }

    fn holds(&self, code: Keycode) -> bool {
        self.0.iter().any(|(held, ..)| *held == code)
    }
}

/// What the thread of the keys is told.
enum Order {
    /// The keys to watch for, and whom to tell once they are taken or refused.
    Keys(Option<Chord>, Option<Chord>, Sender<()>),
    Escape(bool),
    Show(Option<Picture>),
    Quit,
}

/// The connection to the X server, with the thread that waits on it. Dropping it ends the thread.
struct Server {
    conn: Arc<RustConnection>,
    /// A window nobody sees: a message to it wakes the thread.
    window: Window,
    /// What kind of message that is.
    wake: Atom,
    orders: Sender<Order>,
    /// Why the keys could not be taken, if they could not.
    trouble: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Connects, and starts the thread. `tell` hears what the user presses.
    fn new(tell: Tell) -> Result<Self, String> {
        let (conn, number) = x11rb::connect(None).map_err(|e| e.to_string())?;
        let conn = Arc::new(conn);
        let (window, wake, root) = {
            let conn: &RustConnection = &conn;
            let root = conn.setup().roots.get(number).ok_or("the display has no screen")?.root;
            let window = conn.generate_id().map_err(|e| e.to_string())?;
            let (depth, class, visual) =
                (x11rb::COPY_DEPTH_FROM_PARENT, WindowClass::INPUT_ONLY, x11rb::COPY_FROM_PARENT);
            let made = conn.create_window(depth, window, root, 0, 0, 1, 1, 0, class, visual, &CreateWindowAux::new());
            made.map_err(|e| e.to_string())?.check().map_err(|e| e.to_string())?;
            let wake = conn.intern_atom(false, b"ATROXABOT_ORDERS").map_err(|e| e.to_string())?;
            (window, wake.reply().map_err(|e| e.to_string())?.atom, root)
        };
        let (orders, received) = mpsc::channel();
        let trouble = Arc::new(Mutex::new(None));
        let watch = Watch {
            conn: Arc::clone(&conn),
            number,
            root,
            tell,
            trouble: Arc::clone(&trouble),
            chords: Vec::new(),
            escape: false,
            escaped: false,
            held: Held::default(),
            pill: None,
            no_pill: false,
        };
        let thread = thread::Builder::new().name("atroxabot-keys".into());
        let thread = thread.spawn(move || watch.run(&received)).map_err(|e| e.to_string())?;
        Ok(Self { conn, window, wake, orders, trouble, thread: Some(thread) })
    }

    fn order(&self, order: Order) {
        if self.orders.send(order).is_err() {
            return;
        }
        let conn: &RustConnection = &self.conn;
        // With no kind of event asked for it goes to whoever made the window: the thread, on this connection.
        let message = ClientMessageEvent::new(32, self.window, self.wake, [0_u32; 5]);
        let sent = conn.send_event(false, self.window, EventMask::NO_EVENT, message).map(VoidCookie::ignore_error);
        if let Err(e) = sent.and_then(|()| conn.flush()) {
            log::error(format!("the thread of the keys is not woken: {e}"));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.order(Order::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What the thread of the keys works with.
struct Watch {
    conn: Arc<RustConnection>,
    /// Which screen of the display is the user's.
    number: usize,
    root: Window,
    tell: Tell,
    trouble: Arc<Mutex<Option<String>>>,
    /// The user's keys that were taken.
    chords: Vec<Grab>,
    /// Esc is wanted: the user dictates.
    escape: bool,
    /// Esc is taken.
    escaped: bool,
    held: Held,
    pill: Option<Pill>,
    /// A window for the picture could not be made: not tried for every picture again.
    no_pill: bool,
}

impl Watch {
    /// The thread: follows the keys and shows the picture until it is told to quit.
    fn run(mut self, orders: &Receiver<Order>) {
        let mut waiting = None;
        loop {
            let event = match waiting.take() {
                Some(event) => event,
                None => match self.conn.wait_for_event() {
                    Ok(event) => event,
                    Err(e) => {
                        log::error(format!("the keys are watched no more: {e}"));
                        return;
                    }
                },
            };
            match event {
                Event::KeyPress(key) => self.pressed(&key),
                Event::KeyRelease(key) => match self.comes_next() {
                    // A key that is held down repeats: up and down again at the same instant.
                    Some(Event::KeyPress(again)) if again.detail == key.detail && again.time == key.time => {
                        self.held.repeats(key.detail, key.time);
                    }
                    next => {
                        self.released(&key);
                        waiting = next;
                    }
                },
                Event::Error(e) => log::error(format!("the display refused a request: {e:?}")),
                _ => {}
            }
            if !self.obey(orders) {
                break;
            }
            if let Err(e) = self.conn.flush() {
                log::error(format!("the keys are watched no more: {e}"));
                return;
            }
        }
        self.leave();
    }

    /// The event after this one, if the server sent it already.
    fn comes_next(&self) -> Option<Event> {
        if let Ok(Some(event)) = self.conn.poll_for_event() {
            return Some(event);
        }
        // Whatever the server sent before it answers this was read once it has answered.
        self.conn.get_input_focus().ok()?.reply().ok()?;
        self.conn.poll_for_event().ok().flatten()
    }

    fn tell(&self, pressed: Pressed) {
        (*locked(&self.tell))(pressed);
    }

    fn pressed(&mut self, key: &KeyPressEvent) {
        let mods = u16::from(key.state) & MODIFIERS;
        let mut taken = self.chords.iter().copied().chain(self.escaped.then_some(ESC));
        let Some(grab) = taken.find(|grab| grab.code == key.detail && grab.mods == mods) else { return };
        let said = self.held.down(grab.code, grab.says, key.time);
        // Esc that only was not given back yet is nobody's.
        if let Some(pressed) = said.filter(|pressed| *pressed != Pressed::Escape || self.escape) {
            self.tell(pressed);
        }
    }

    fn released(&mut self, key: &KeyPressEvent) {
        if let Some(pressed) = self.held.up(key.detail) {
            self.tell(pressed);
        }
        self.give_escape_back();
    }

    /// Does what the desk asked for since. Returns whether the thread goes on.
    fn obey(&mut self, orders: &Receiver<Order>) -> bool {
        // Of several pictures that wait only the last is worth showing.
        let mut picture = None;
        loop {
            match orders.try_recv() {
                Ok(Order::Keys(dictate, again, settled)) => {
                    self.watch_for(dictate, again);
                    let _ = settled.send(());
                }
                Ok(Order::Escape(on)) => self.take_escape(on),
                Ok(Order::Show(shown)) => picture = Some(shown),
                Ok(Order::Quit) | Err(TryRecvError::Disconnected) => return false,
                Err(TryRecvError::Empty) => break,
            }
        }
        match picture {
            Some(Some(picture)) => self.show(&picture),
            Some(None) => {
                if let Some(pill) = &mut self.pill {
                    pill.hide(&self.conn);
                }
            }
            None => {}
        }
        true
    }

    /// Takes `grab` from every program, whichever lock is on.
    fn take(&self, grab: Grab) -> Result<(), ReplyError> {
        let conn: &RustConnection = &self.conn;
        for lock in LOCKS {
            let mods = ModMask::from(grab.mods | lock);
            conn.grab_key(false, self.root, mods, grab.code, GrabMode::ASYNC, GrabMode::ASYNC)?.check()?;
        }
        Ok(())
    }

    /// Gives `grab` back, whatever of it was taken.
    fn give_back(&self, grab: Grab) {
        let conn: &RustConnection = &self.conn;
        for lock in LOCKS {
            if let Ok(given) = conn.ungrab_key(grab.code, self.root, ModMask::from(grab.mods | lock)) {
                given.ignore_error();
            }
        }
    }

    /// Watches for other keys: those there were are given back first.
    fn watch_for(&mut self, dictate: Option<Chord>, again: Option<Chord>) {
        for grab in std::mem::take(&mut self.chords) {
            self.give_back(grab);
        }
        let mut trouble = None;
        for (chord, says) in [(dictate, Pressed::Down), (again, Pressed::Again)] {
            let Some(chord) = chord else { continue };
            let Some(grab) = Grab::of(chord, says) else { continue };
            // The same keys twice are the first.
            if self.chords.iter().any(|known| (known.code, known.mods) == (grab.code, grab.mods)) {
                continue;
            }
            match self.take(grab) {
                Ok(()) => self.chords.push(grab),
                Err(e) => {
                    self.give_back(grab);
                    log::error(format!("{} cannot be taken: {e}", chord.text()));
                    if trouble.is_none() {
                        trouble = Some(refused(chord, &e));
                    }
                }
            }
        }
        *locked(&self.trouble) = trouble;
    }

    fn take_escape(&mut self, on: bool) {
        self.escape = on;
        if on && !self.escaped {
            match self.take(ESC) {
                Ok(()) => self.escaped = true,
                Err(e) => {
                    self.give_back(ESC);
                    log::error(format!("Esc cannot be taken: {e}"));
                }
            }
        }
        self.give_escape_back();
    }

    /// Gives Esc back once it is not wanted and is up: given back while it is down, its repeats would
    /// reach the program in front.
    fn give_escape_back(&mut self) {
        if !self.escape && self.escaped && !self.held.holds(ESCAPE) {
            self.give_back(ESC);
            self.escaped = false;
        }
    }

    fn show(&mut self, picture: &Picture) {
        let conn: &RustConnection = &self.conn;
        let setup = conn.setup();
        let Some(screen) = setup.roots.get(self.number) else { return };
        let shown = self.pill.as_ref().is_some_and(|pill| pill.shown);
        if !shown && !composited(conn, self.number) {
            return;
        }
        if self.pill.is_none() && !self.no_pill {
            self.pill = Pill::new(conn, screen);
            self.no_pill = self.pill.is_none();
        }
        let swapped = setup.image_byte_order == ImageOrder::MSB_FIRST;
        if let Some(pill) = &mut self.pill
            && let Err(e) = pill.show(conn, picture, swapped)
        {
            log::error(format!("what is dictated cannot be shown: {e}"));
        }
    }

    /// Gives back what was taken and takes the picture away, before the thread ends.
    fn leave(mut self) {
        let taken = std::mem::take(&mut self.chords);
        for grab in taken.into_iter().chain(self.escaped.then_some(ESC)) {
            self.give_back(grab);
        }
        if let Some(pill) = self.pill.take() {
            pill.close(&self.conn);
        }
        let _ = self.conn.flush();
    }
}

/// The visual of `screen` whose pixels are blue, green, red and alpha, a byte each.
fn argb(screen: &xproto::Screen) -> Option<xproto::Visualid> {
    let deep = screen.allowed_depths.iter().filter(|depth| depth.depth == 32);
    let mut visuals = deep.flat_map(|depth| &depth.visuals);
    let fits = |visual: &&xproto::Visualtype| {
        let masks = (visual.red_mask, visual.green_mask, visual.blue_mask);
        visual.class == VisualClass::TRUE_COLOR && masks == (0xFF0000, 0xFF00, 0xFF)
    };
    visuals.find(fits).map(|visual| visual.visual_id)
}

/// The atom called `name`.
fn atom(conn: &RustConnection, name: &str) -> Option<Atom> {
    Some(conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom)
}

/// Whether somebody blends the windows of `screen`: without, what is see-through in a window is black.
fn composited(conn: &RustConnection, screen: usize) -> bool {
    let owner = || {
        let selection = atom(conn, &format!("_NET_WM_CM_S{screen}"))?;
        Some(conn.get_selection_owner(selection).ok()?.reply().ok()?.owner)
    };
    owner().is_some_and(|owner| owner != x11rb::NONE)
}

/// A window that is a picture: no frame, on top of everything, and nothing to the mouse or the keyboard.
struct Pill {
    window: Window,
    colormap: xproto::Colormap,
    context: xproto::Gcontext,
    at: (i32, i32),
    size: (u32, u32),
    shown: bool,
}

impl Pill {
    fn new(conn: &RustConnection, screen: &xproto::Screen) -> Option<Self> {
        let visual = argb(screen)?;
        let made = || -> Result<Self, ReplyOrIdError> {
            let (colormap, window, context) = (conn.generate_id()?, conn.generate_id()?, conn.generate_id()?);
            conn.create_colormap(ColormapAlloc::NONE, colormap, screen.root, visual)?;
            // Deeper than what it is on, it needs colours and a border of its own; and no window manager
            // is to frame it or give it the keyboard.
            let how = CreateWindowAux::new().background_pixel(0_u32).border_pixel(0_u32);
            let how = how.override_redirect(1_u32).colormap(colormap);
            let class = WindowClass::INPUT_OUTPUT;
            conn.create_window(32, window, screen.root, 0, 0, 1, 1, 0, class, visual, &how)?.check()?;
            conn.create_gc(context, window, &CreateGCAux::new())?;
            // No part of it is the mouse's: a click goes to what is under it.
            let (set, input) = (shape::SO::SET, shape::SK::INPUT);
            if let Err(e) = conn.shape_rectangles(set, input, ClipOrdering::UNSORTED, window, 0, 0, &[]) {
                log::error(format!("the picture is in the mouse's way: {e}"));
            }
            Ok(Self { window, colormap, context, at: (0, 0), size: (1, 1), shown: false })
        };
        made().inspect_err(|e| log::error(format!("what is dictated cannot be shown: {e}"))).ok()
    }

    /// Shows `picture`; `swapped` for a server that reads its pixels from the other end.
    fn show(&mut self, conn: &RustConnection, picture: &Picture, swapped: bool) -> Result<(), ConnectionError> {
        let (width, height) = picture.size;
        let row = width as usize * 4;
        let bytes = row * height as usize;
        if bytes == 0 || picture.pixels.len() != bytes || width.max(height) > LARGEST {
            return Ok(());
        }
        // As many rows at a time as the server takes in one request.
        let rows = (conn.maximum_request_bytes().saturating_sub(PUT_IMAGE) / row).min(height as usize);
        if rows == 0 {
            return Ok(());
        }
        // Over whatever else is on top by now.
        let mut how = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
        if !self.shown || self.at != picture.at {
            how = how.x(picture.at.0).y(picture.at.1);
        }
        if self.size != picture.size {
            how = how.width(width).height(height);
        }
        conn.configure_window(self.window, &how)?;
        (self.at, self.size) = (picture.at, picture.size);
        if !std::mem::replace(&mut self.shown, true) {
            conn.map_window(self.window)?;
        }
        let pixels: Cow<'_, [u8]> = if swapped {
            Cow::Owned(
                picture
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|pixel| [pixel[3], pixel[2], pixel[1], pixel[0]])
                    .collect(),
            )
        } else {
            Cow::Borrowed(&picture.pixels[..])
        };
        for (band, pixels) in pixels.chunks(rows * row).enumerate() {
            let (window, context, format) = (self.window, self.context, ImageFormat::Z_PIXMAP);
            let (high, top) = ((pixels.len() / row) as u16, (band * rows) as i16);
            conn.put_image(format, window, context, width as u16, high, 0, top, 0, 32, pixels)?;
        }
        Ok(())
    }

    fn hide(&mut self, conn: &RustConnection) {
        if std::mem::take(&mut self.shown)
            && let Err(e) = conn.unmap_window(self.window)
        {
            log::error(format!("the picture stays: {e}"));
        }
    }

    fn close(self, conn: &RustConnection) {
        let closed = [conn.destroy_window(self.window), conn.free_gc(self.context), conn.free_colormap(self.colormap)];
        for cookie in closed.into_iter().flatten() {
            cookie.ignore_error();
        }
    }
}

/// The keys that work in every program and the picture over all of them, where an X server gives a program
/// both; and the command, on every desktop. Dropping it ends its threads, gives the keys back, closes the
/// window and removes the socket.
pub struct Desk {
    /// The command, kept for as long as the desk is. None where it could not be heard.
    _command: Option<Heard>,
    /// The keys and the picture. None on Wayland, and where no display answers.
    server: Option<Server>,
    /// What to say where there is no server.
    without: &'static str,
}

impl Desk {
    /// Starts it. `tell` hears what the user presses, or asks for with the command.
    pub fn new(tell: impl Fn(Pressed) + Send + 'static) -> Result<Self, String> {
        let tell: Box<dyn Fn(Pressed) + Send> = Box::new(tell);
        let tell: Tell = Arc::new(Mutex::new(tell));
        let command = socket().and_then(|path| Heard::at(path, Arc::clone(&tell)));
        if let Err(e) = &command {
            log::error(format!("the command to dictate is not heard: {e}"));
        }
        let (server, without) = if wayland() {
            (None, ON_WAYLAND)
        } else {
            let server = Server::new(tell).inspect_err(|e| log::error(format!("the keys cannot be watched: {e}")));
            (server.ok(), NO_DISPLAY)
        };
        match command {
            // Neither keys nor the command: nothing of it works.
            Err(why) if server.is_none() => Err(format!("The command to dictate cannot be listened for: {why}.")),
            command => Ok(Self { _command: command.ok(), server, without }),
        }
    }

    /// The keys to watch for. Whether they could be taken is known when this returns, or a moment later.
    pub fn keys(&self, dictate: Option<Chord>, again: Option<Chord>) {
        let Some(server) = &self.server else { return };
        let (settled, hears) = mpsc::channel();
        server.order(Order::Keys(dictate, again, settled));
        let _ = hears.recv_timeout(SETTLES);
    }

    /// Whether Esc is taken too.
    pub fn take_escape(&self, on: bool) {
        if let Some(server) = &self.server {
            server.order(Order::Escape(on));
        }
    }

    /// Whether the user chooses their keys: nothing to do here, where the app's own window hears them.
    #[allow(clippy::unused_self, reason = "the same call on every platform")]
    pub fn choose(&self, _on: bool) {}

    /// The picture to show; none to take it away.
    pub fn show(&self, picture: Option<Picture>) {
        if let Some(server) = &self.server {
            server.order(Order::Show(picture));
        }
    }

    /// What keeps it from working: no keys to watch at all, or keys another program has.
    pub fn trouble(&self) -> Option<String> {
        match &self.server {
            Some(server) => locked(&server.trouble).clone(),
            None => Some(self.without.to_owned()),
        }
    }
}

/// A part of the desktop, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Area {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Area {
    fn holds(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x.saturating_add(self.width) && y < self.y.saturating_add(self.height)
    }

    /// The part of it that is in `other` too, if there is one.
    fn within(self, other: Self) -> Option<Self> {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let right = self.x.saturating_add(self.width).min(other.x.saturating_add(other.width));
        let bottom = self.y.saturating_add(self.height).min(other.y.saturating_add(other.height));
        let (width, height) = (right.saturating_sub(x), bottom.saturating_sub(y));
        (width > 0 && height > 0).then_some(Self { x, y, width, height })
    }
}

/// The monitors of the display.
fn monitors(conn: &RustConnection, root: Window) -> Vec<Area> {
    let Some(reply) = conn.randr_get_monitors(root, true).ok().and_then(|asked| asked.reply().ok()) else {
        return Vec::new();
    };
    let area = |monitor: &x11rb::protocol::randr::MonitorInfo| Area {
        x: monitor.x.into(),
        y: monitor.y.into(),
        width: monitor.width.into(),
        height: monitor.height.into(),
    };
    reply.monitors.iter().map(area).collect()
}

/// The area that no panel covers, of the desktop numbered `desktop`: of the first where that one has none.
/// `areas` holds four numbers for each desktop.
fn work_of(areas: &[u32], desktop: usize) -> Option<Area> {
    let (each, _) = areas.as_chunks::<4>();
    let area: [u32; 4] = *each.get(desktop).or_else(|| each.first())?;
    let [x, y, width, height] = area.map(|number| number as i32);
    (width > 0 && height > 0).then_some(Area { x, y, width, height })
}

/// The area of the desktop in use that no panel covers, as the window manager tells it.
fn work_area(conn: &RustConnection, root: Window) -> Option<Area> {
    let numbers = |name: &str| -> Option<Vec<u32>> {
        let property = conn.get_property(false, root, atom(conn, name)?, AtomEnum::CARDINAL, 0, 4096);
        Some(property.ok()?.reply().ok()?.value32()?.collect())
    };
    let desktop = numbers("_NET_CURRENT_DESKTOP").and_then(|numbers| numbers.first().copied()).unwrap_or(0);
    work_of(&numbers("_NET_WORKAREA")?, desktop as usize)
}

/// Pixels for each logical pixel, from the dots per inch the user's settings name.
fn scale_of(dpi: Option<&str>) -> f32 {
    let dpi = dpi.and_then(|dpi| dpi.trim().parse::<f32>().ok()).filter(|dpi| dpi.is_finite());
    dpi.map_or(1.0, |dpi| (dpi / 96.0).clamp(1.0, 4.0))
}

/// The screen the mouse is on. None where no picture can be shown over the other programs.
pub fn screen() -> Option<Screen> {
    if wayland() {
        return None;
    }
    let (conn, number) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(number)?;
    if argb(root).is_none() || !composited(&conn, number) {
        return None;
    }
    let whole = Area { x: 0, y: 0, width: root.width_in_pixels.into(), height: root.height_in_pixels.into() };
    let mouse = conn.query_pointer(root.root).ok()?.reply().ok()?;
    let (x, y) = (i32::from(mouse.root_x), i32::from(mouse.root_y));
    let monitor = monitors(&conn, root.root).into_iter().find(|monitor| monitor.holds(x, y)).unwrap_or(whole);
    // The window manager tells one area for all monitors together.
    let area = work_area(&conn, root.root).and_then(|work| monitor.within(work)).unwrap_or(monitor);
    let settings = x11rb::resource_manager::new_from_default(&conn).ok();
    let scale = scale_of(settings.as_ref().and_then(|settings| settings.get_string("Xft.dpi", "")));
    Some(Screen { at: (area.x, area.y), size: (area.width, area.height), scale })
}

/// The clipboard, kept for as long as the app runs: under X11 what was copied is only there while the
/// program that copied it is.
static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

/// Works with the clipboard.
fn clipboard<T>(work: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>) -> Result<T, String> {
    let mut kept = locked(&CLIPBOARD);
    let clipboard = match &mut *kept {
        Some(clipboard) => clipboard,
        none => none.insert(arboard::Clipboard::new().map_err(|e| e.to_string())?),
    };
    work(clipboard).map_err(|e| e.to_string())
}

/// Whether a window whose class is `class` (its two names, each ended by a zero) is a terminal.
fn is_terminal(class: &[u8]) -> bool {
    class.split(|byte| *byte == 0).any(|name| {
        let name = String::from_utf8_lossy(name).to_lowercase();
        TERMINALS.iter().any(|known| name == *known || (known.len() > 2 && name.contains(*known)))
    })
}

/// Whether the window in front is a terminal.
fn in_terminal(conn: &RustConnection, root: Window) -> bool {
    let class = || {
        let active = atom(conn, "_NET_ACTIVE_WINDOW")?;
        let window =
            conn.get_property(false, root, active, AtomEnum::WINDOW, 0, 1).ok()?.reply().ok()?.value32()?.next()?;
        Some(conn.get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64).ok()?.reply().ok()?.value)
    };
    class().is_some_and(|class| is_terminal(&class))
}

/// The key that types `symbol` on this keyboard: `symbols` holds what each key types, `each` for a key,
/// from the key numbered `first` on.
fn key_of(symbols: &[u32], each: usize, first: Keycode, symbol: u32) -> Option<Keycode> {
    if each == 0 {
        return None;
    }
    let at = symbols.chunks(each).position(|key| key.first() == Some(&symbol))?;
    Keycode::try_from(at).ok()?.checked_add(first)
}

/// Waits until the user holds no key: with a modifier Ctrl+V would be something else, and while a key that
/// was taken is down, every key goes to whoever took it. Returns whether.
fn let_go(conn: &RustConnection, root: Window) -> bool {
    let start = Instant::now();
    loop {
        let mouse = conn.query_pointer(root).ok().and_then(|asked| asked.reply().ok());
        let keys = conn.query_keymap().ok().and_then(|asked| asked.reply().ok());
        let modifier = mouse.is_none_or(|mouse| (u16::from(mouse.mask) & MODIFIERS) != 0);
        if !modifier && keys.is_none_or(|keys| keys.keys == [0; 32]) {
            return true;
        }
        if start.elapsed() > LET_GO {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Presses (or lets go of) `keys`, one after the other.
fn press(conn: &RustConnection, keys: &[(Keycode, bool)]) -> Result<(), ReplyError> {
    for (key, down) in keys {
        let kind = if *down { xproto::KEY_PRESS_EVENT } else { xproto::KEY_RELEASE_EVENT };
        conn.xtest_fake_input(kind, *key, x11rb::CURRENT_TIME, x11rb::NONE, 0, 0, 0)?.check()?;
    }
    Ok(())
}

/// Types the keys that paste, into the program in front. Returns whether it did.
fn type_paste() -> bool {
    let Ok((conn, number)) = x11rb::connect(None) else { return false };
    let setup = conn.setup();
    let Some(root) = setup.roots.get(number).map(|screen| screen.root) else { return false };
    let can = matches!(conn.extension_information(xtest::X11_EXTENSION_NAME), Ok(Some(_)));
    if !can || !let_go(&conn, root) {
        return false;
    }
    // Where the keys are on this keyboard: V is elsewhere on some, and Ctrl on a few.
    let (first, count) = (setup.min_keycode, setup.max_keycode.saturating_sub(setup.min_keycode).saturating_add(1));
    let typed = conn.get_keyboard_mapping(first, count).ok().and_then(|asked| asked.reply().ok());
    let key = |symbol: u32, otherwise: Keycode| {
        let found =
            typed.as_ref().and_then(|typed| key_of(&typed.keysyms, typed.keysyms_per_keycode.into(), first, symbol));
        found.unwrap_or(otherwise)
    };
    let (control, shift, v) = (key(CONTROL_L, LEFT_CONTROL), key(SHIFT_L, LEFT_SHIFT), key(SMALL_V, KEY_V));
    let mut keys = vec![(control, true), (shift, true), (v, true), (v, false), (shift, false), (control, false)];
    if !in_terminal(&conn, root) {
        keys.retain(|(key, _)| *key != shift);
    }
    if let Err(e) = press(&conn, &keys) {
        log::error(format!("the words cannot be typed: {e}"));
        // Nothing stays down for it.
        for up in keys.iter().filter(|(_, down)| !down) {
            let _ = press(&conn, &[*up]);
        }
        return false;
    }
    true
}

/// Hands `text` to `wl-copy`, which keeps it for the Wayland session. Returns whether it took it.
fn wl_copy(text: &str) -> bool {
    let mut program = Command::new("wl-copy");
    let Ok(mut child) = program.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
        return false;
    };
    // Its input is closed once the text is written: it reads to the end.
    let written = child.stdin.take().is_some_and(|mut input| input.write_all(text.as_bytes()).is_ok());
    child.wait().is_ok_and(|status| status.success()) && written
}

/// Puts `text` on the clipboard, to stay there.
fn copy(text: &str) -> Result<(), String> {
    if wayland() && wl_copy(text) {
        return Ok(());
    }
    clipboard(|clipboard| clipboard.set_text(text)).map_err(|e| format!("It could not be copied: {e}"))
}

/// Whether the program in front is a terminal, where X says which one is.
fn at_a_prompt() -> bool {
    let Ok((conn, number)) = x11rb::connect(None) else { return false };
    conn.setup().roots.get(number).is_some_and(|screen| in_terminal(&conn, screen.root))
}

/// Puts `text` where the user types; or, with no `paste` or no way to type there, on the clipboard. Blocks
/// for about as long as the program in front takes: not for the thread that draws.
pub fn paste(text: &str, paste: bool, how: &Speech) -> Result<Pasted, String> {
    // No program is asked what stands before its cursor here: it is as the user speaks. Only a terminal is
    // known, where X says what is in front: a line break put into one runs what stands there.
    let before = if paste && !wayland() && at_a_prompt() { Before::Prompt } else { Before::Unseen };
    let text = placed(text, &before, how);
    let text = text.as_str();
    if !paste {
        return copy(text).map(|()| Pasted::Copied(String::new()));
    }
    if wayland() {
        copy(text)?;
        let mut program = Command::new("wtype");
        program.args(["-M", "ctrl", "-k", "v", "-m", "ctrl"]);
        let typed = program.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        let there = typed.is_ok_and(|status| status.success());
        return Ok(if there { Pasted::There } else { Pasted::Copied(PRESS.to_owned()) });
    }
    // Text only: whatever else was there is not put back.
    let before = clipboard(arboard::Clipboard::get_text).ok();
    // What only comes by is not for the clipboard's history.
    clipboard(|clipboard| clipboard.set().exclude_from_history().text(text))
        .map_err(|e| format!("It could not be copied: {e}"))?;
    if !type_paste() {
        return Ok(Pasted::Copied(PRESS.to_owned()));
    }
    thread::sleep(TAKES);
    if let Some(before) = before {
        let _ = clipboard(|clipboard| clipboard.set_text(before));
    }
    Ok(Pasted::There)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `Tell` that passes on what it hears.
    fn teller() -> (Tell, Receiver<Pressed>) {
        let (said, hears) = mpsc::channel();
        let tell: Box<dyn Fn(Pressed) + Send> = Box::new(move |pressed| {
            let _ = said.send(pressed);
        });
        (Arc::new(Mutex::new(tell)), hears)
    }

    #[test]
    fn a_line_of_the_command_is_one_of_four_words() {
        assert_eq!(asked(b"toggle\n"), Some(Pressed::Toggle));
        assert_eq!(asked(b"start"), Some(Pressed::Begin));
        assert_eq!(asked(b" stop \r\n"), Some(Pressed::End));
        assert_eq!(asked(b"cancel\nstart\n"), Some(Pressed::Escape), "one line only");
        for (word, pressed) in WORDS {
            assert_eq!(asked(format!("{word}\n").as_bytes()), Some(pressed));
        }
        let nothing: [&[u8]; 8] =
            [b"", b"\n", b"Toggle\n", b"toggle now\n", b"\ntoggle\n", b"tog\0gle", b"toggl", &[0xFF; LONGEST]];
        for line in nothing {
            assert_eq!(asked(line), None, "{line:?}");
        }
    }

    #[test]
    fn what_connects_is_heard_for_one_short_line() {
        let hears = |said: &[u8]| {
            let (mut theirs, ours) = UnixStream::pair().expect("two sockets");
            theirs.write_all(said).expect("room for it");
            drop(theirs);
            hear(&ours)
        };
        assert_eq!(hears(b"toggle\n"), Some(Pressed::Toggle));
        assert_eq!(hears(b"stop"), Some(Pressed::End), "the line may end with the connection");
        assert_eq!(hears(b""), None);
        assert_eq!(hears(&[b'a'; 4096]), None, "no more than a line is read");
        let mut long = [b' '; LONGEST + 8];
        long[LONGEST..LONGEST + 6].copy_from_slice(b"toggle");
        assert_eq!(hears(&long), None, "what comes after the longest line is not read");
    }

    #[test]
    fn the_command_reaches_the_app_that_listens() {
        let path = std::env::temp_dir().join(format!("atroxabot-test-{}.sock", std::process::id()));
        assert!(say(&path, "toggle").is_err_and(|why| why.contains("not running")));
        let (tell, hears) = teller();
        let listening = Heard::at(path.clone(), tell).expect("a socket");
        assert_eq!(fs::metadata(&path).expect("the socket").permissions().mode() & 0o777, 0o600);
        assert!(Heard::at(path.clone(), teller().0).is_err(), "the one that listens keeps it");
        assert_eq!(say(&path, "louder"), Err("Say toggle, start, stop or cancel.".to_owned()));
        for (word, pressed) in WORDS {
            say(&path, word).expect("somebody listens");
            assert_eq!(hears.recv_timeout(Duration::from_secs(5)), Ok(pressed));
        }
        drop(listening);
        assert!(!path.exists(), "the socket goes with it");
        // One that was left behind is in nobody's way.
        drop(UnixListener::bind(&path).expect("a socket"));
        assert!(path.exists());
        drop(Heard::at(path.clone(), teller().0).expect("a socket"));
        assert!(!path.exists());
    }

    #[test]
    fn keys_are_the_servers_numbers_and_modifiers() {
        let grab = |text| Grab::of(Chord::parse(text).expect("keys"), Pressed::Down).map(|grab| (grab.code, grab.mods));
        assert_eq!(grab("Ctrl+Space"), Some((65, 4)));
        assert_eq!(grab("F9"), Some((75, 0)));
        assert_eq!(grab("Ctrl+Alt+Shift+Super+F9"), Some((75, 1 | 4 | 8 | 64)));
        assert_eq!(keycode(KeyCode::Escape), Some(ESCAPE));
        assert_eq!(keycode(KeyCode::KeyV), Some(KEY_V));
        assert_eq!(keycode(KeyCode::ControlLeft), Some(LEFT_CONTROL));
        assert_eq!(keycode(KeyCode::ShiftLeft), Some(LEFT_SHIFT));
        let both = Mods { ctrl: true, alt: true, ..Mods::default() };
        assert_eq!(Grab::of(Chord { mods: both, key: None }, Pressed::Down), None, "modifiers alone");
        let right = Chord { mods: Mods::default(), key: Some(KeyCode::ControlRight) };
        assert_eq!(Grab::of(right, Pressed::Down), None, "a modifier alone");
    }

    #[test]
    fn a_held_key_says_down_once_and_up_once() {
        let mut held = Held::default();
        assert_eq!(held.down(65, Pressed::Down, 1_000), Some(Pressed::Down));
        held.repeats(65, 1_500);
        assert_eq!(held.down(65, Pressed::Down, 1_540), None, "down already");
        assert!(held.holds(65));
        assert_eq!(held.up(65), Some(Pressed::Up));
        assert_eq!(held.up(65), None);
        assert_eq!(held.down(40, Pressed::Again, 2_000), Some(Pressed::Again));
        assert_eq!(held.up(40), None, "only the keys that dictate say they are up");
        assert_eq!(held.down(ESCAPE, Pressed::Escape, 2_100), Some(Pressed::Escape));
        assert!(held.holds(ESCAPE) && !held.holds(40));
    }

    #[test]
    fn a_key_whose_way_up_went_unseen_works_again() {
        let mut held = Held::default();
        assert_eq!(held.down(65, Pressed::Down, 1_000), Some(Pressed::Down));
        assert_eq!(held.down(65, Pressed::Down, 60_000), Some(Pressed::Down));
        assert_eq!(held.up(65), Some(Pressed::Up));
        assert!(!held.holds(65));
    }

    #[test]
    fn a_monitor_is_cut_down_to_what_no_panel_covers() {
        let left = Area { x: 0, y: 0, width: 1920, height: 1080 };
        let right = Area { x: 1920, y: 0, width: 2560, height: 1440 };
        assert!(left.holds(0, 0) && left.holds(1919, 1079) && !left.holds(1920, 500));
        assert!(right.holds(1920, 500) && !right.holds(1919, 500));
        // A panel at the top of both, and one at the bottom of the higher monitor.
        let work = Area { x: 0, y: 30, width: 4480, height: 1370 };
        assert_eq!(left.within(work), Some(Area { x: 0, y: 30, width: 1920, height: 1050 }));
        assert_eq!(right.within(work), Some(Area { x: 1920, y: 30, width: 2560, height: 1370 }));
        assert_eq!(left.within(right), None);
        let huge = Area { x: i32::MAX, y: i32::MAX, width: i32::MAX, height: i32::MAX };
        assert_eq!(left.within(huge), None, "no number is too large");
    }

    #[test]
    fn the_work_area_is_that_of_the_desktop_in_use() {
        let areas = [0, 30, 1920, 1050, 10, 40, 1900, 1000];
        assert_eq!(work_of(&areas, 1), Some(Area { x: 10, y: 40, width: 1900, height: 1000 }));
        assert_eq!(work_of(&areas, 0), Some(Area { x: 0, y: 30, width: 1920, height: 1050 }));
        assert_eq!(work_of(&areas, usize::MAX), work_of(&areas, 0), "the first, where that one has none");
        assert_eq!(work_of(&areas[..7], 1), work_of(&areas, 0), "half an area is none");
        assert_eq!(work_of(&[], 0), None);
        assert_eq!(work_of(&[0, 0, 0, 1080], 0), None);
        assert_eq!(work_of(&[0, 0, u32::MAX, 1080], 0), None);
    }

    #[test]
    fn the_scale_is_read_from_the_dots_per_inch() {
        assert!((scale_of(Some("96")) - 1.0).abs() < f32::EPSILON);
        assert!((scale_of(Some(" 144\n")) - 1.5).abs() < f32::EPSILON);
        assert!((scale_of(Some("192.0")) - 2.0).abs() < f32::EPSILON);
        for odd in [None, Some(""), Some("many"), Some("NaN"), Some("-96"), Some("48")] {
            assert!((scale_of(odd) - 1.0).abs() < f32::EPSILON, "{odd:?}");
        }
        assert!((scale_of(Some("96000")) - 4.0).abs() < f32::EPSILON);
        assert!((scale_of(Some("inf")) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn terminals_are_told_from_other_programs() {
        let terminals: [&[u8]; 8] = [
            b"gnome-terminal-server\0Gnome-terminal\0",
            b"xterm\0XTerm\0",
            b"Alacritty\0Alacritty\0",
            b"org.wezfurlong.wezterm\0org.wezfurlong.wezterm\0",
            b"st\0St\0",
            b"st-256color\0st-256color\0",
            b"kitty\0kitty\0",
            b"urxvt\0URxvt\0",
        ];
        for class in terminals {
            assert!(is_terminal(class), "{}", String::from_utf8_lossy(class));
        }
        let others: [&[u8]; 6] = [
            b"Navigator\0firefox\0",
            b"steam\0Steam\0",
            b"code\0Code\0",
            b"",
            b"\0\0",
            &[0xFF, 0xFE, 0, b's', b't', b'r'],
        ];
        for class in others {
            assert!(!is_terminal(class), "{}", String::from_utf8_lossy(class));
        }
    }

    #[test]
    fn a_key_is_found_by_what_it_types() {
        // Two symbols for each key, from the eighth on: V is the third key here.
        let symbols = [0x61, 0x41, CONTROL_L, 0, SMALL_V, 0x56, 0x6B, SMALL_V];
        assert_eq!(key_of(&symbols, 2, 8, SMALL_V), Some(10));
        assert_eq!(key_of(&symbols, 2, 8, CONTROL_L), Some(9));
        assert_eq!(key_of(&symbols, 2, 8, SHIFT_L), None);
        assert_eq!(key_of(&symbols, 0, 8, SMALL_V), None);
        assert_eq!(key_of(&[], 2, 8, SMALL_V), None);
        assert_eq!(key_of(&symbols, 2, 254, SMALL_V), None, "no key has a number that large");
    }

    #[test]
    fn the_desk_starts_and_stops_with_nothing_to_watch() {
        // With neither a display nor a folder for the socket there is no desk, and that is said.
        let Ok(desk) = Desk::new(|_| {}) else { return };
        desk.keys(None, None);
        desk.take_escape(true);
        desk.take_escape(false);
        desk.choose(true);
        desk.show(None);
        assert!(screen().is_none_or(|screen| screen.scale >= 1.0 && screen.size.0 > 0));
    }

    /// Shows a grey bar at the top of the screen for a moment, over whatever is there, and takes it away.
    #[test]
    #[ignore = "shows something on the screen"]
    fn live_a_picture_is_shown_over_everything() {
        let desk = Desk::new(|_| {}).expect("a display");
        let screen = screen().expect("a screen whose windows are blended");
        let size = (240, 40);
        for step in 0..60_u8 {
            let alpha = 200_u32.min(u32::from(step) * 8);
            let (grey, alpha) = ((90 * alpha / 255) as u8, alpha as u8);
            let pixels = [grey, grey, grey, alpha].repeat((size.0 * size.1) as usize);
            let at = (screen.at.0 + (screen.size.0 - 240) / 2, screen.at.1 + 20);
            desk.show(Some(Picture { size, pixels, at }));
            thread::sleep(Duration::from_millis(16));
        }
        desk.show(None);
    }

    /// Takes Ctrl+Alt+F9 from every program for ten seconds and prints what is done with it.
    #[test]
    #[ignore = "takes keys from every program"]
    fn live_the_keys_are_heard_in_every_program() {
        let desk = Desk::new(|pressed| println!("{pressed:?}")).expect("a display");
        desk.keys(Chord::parse("Ctrl+Alt+F9"), None);
        desk.take_escape(true);
        println!("trouble: {:?}", desk.trouble());
        thread::sleep(Duration::from_secs(10));
    }
}
