//! Operating-system integration through the tools each platform ships with:
//! opening URLs and folders and the native file pickers.
//! Every argument is passed to the program directly, and text that is not
//! ours never becomes part of a script. Only a terminal the user sees runs a
//! line through a shell ([`run_in_terminal`]), each part of it quoted.
//!
//! The pickers block until the user answers, so call them on a worker thread.
//!
//! ponytail: the picker runs a helper process (PowerShell / `osascript` /
//! `zenity`/`kdialog`) instead of linking the platform dialog APIs; it takes
//! a moment to appear. Swap in direct Win32/Cocoa/portal calls if that grates.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
use crate::win32::{GetCurrentProcess, Handle, wide};

pub use atroxabot_core::process::no_window;

/// The Windows creation flag that opens no console window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Starts `command` detached from our stdio and reaps it in the background.
/// What it opens is the user's: it stays when the app ends.
fn launch(mut command: Command) -> io::Result<()> {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = atroxabot_core::process::spawn_lasting(&mut command, CREATE_NO_WINDOW)?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Opens `url` in the default browser.
///
/// # Errors
/// The launcher could not be started.
pub fn open_url(url: &str) -> io::Result<()> {
    let command = if cfg!(target_os = "windows") {
        let mut c = Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    launch(command)
}

/// `path` as the system itself writes it: in full, with its own separators,
/// and on Windows without `.` and `..`. The file manager is handed nothing
/// else. Explorer takes a `/` for the start of a switch: given
/// `C:\project\docs/plan.md`, which is how a link in a reply names a file,
/// it opens the Documents folder instead. Nor does it know the long form of a
/// path (`\\?\C:\project`). Nothing is looked up for it, so a path that is
/// not there stays what it was.
fn native(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(target_os = "windows")]
    {
        use std::path::{Component, Prefix};
        let mut parts = path.components();
        if let Some(Component::Prefix(prefix)) = parts.next()
            && let Prefix::VerbatimDisk(drive) = prefix.kind()
        {
            // The rest begins at the drive's root, which a path is joined to as it stands.
            let mut plain = PathBuf::from(format!("{}:", char::from(drive)));
            plain.push(parts.as_path());
            return plain;
        }
    }
    path
}

/// The command that has the system open `path`: a folder in the file
/// manager, a file in the program the user chose for its kind. It is
/// handed the path as the system writes it ([`native`]).
fn opening(path: &Path) -> Command {
    let program = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut command = Command::new(program);
    command.arg(native(path));
    command
}

/// Shows `path` in the file manager.
///
/// # Errors
/// The file manager could not be started.
pub fn open_folder(path: &Path) -> io::Result<()> {
    launch(opening(path))
}

/// Opens a file or folder that a reply links to, as safely as a link: a
/// folder in the file manager, a document of a kind that only shows
/// (a page, a picture, a PDF, text; [`opens_itself`]) in the program the
/// user chose for it, and anything else (a program, a script, a shortcut,
/// source code a double-click might run) shown in its folder instead, never
/// started. A reply's words may come from a page the agent read: a click on
/// them never runs a program.
///
/// # Errors
/// The program that opens it could not be started.
pub fn open_file(path: &Path) -> io::Result<()> {
    // A folder with an extension may be a bundle (`.app`) that opening would start.
    if path.is_dir() && path.extension().is_none() {
        return open_folder(path);
    }
    if path.is_file() && opens_itself(path) {
        return launch(opening(path));
    }
    reveal(path)
}

/// Whether a file of `path`'s kind only shows when it is opened: pages,
/// pictures, sound and video, PDFs, text, data and office documents that
/// hold no macros. Not a program, a script, a shortcut or source code
/// (`.js` and `.py` run on a double-click on Windows), nor a document that
/// may carry macros (`.docm`, `.xls`).
#[must_use]
pub fn opens_itself(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|e| e.to_str()) else { return false };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "html"
            | "htm"
            | "xhtml"
            | "svg"
            | "pdf"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "avif"
            | "heic"
            | "tif"
            | "tiff"
            | "ico"
            | "mp3"
            | "wav"
            | "ogg"
            | "oga"
            | "flac"
            | "m4a"
            | "aac"
            | "opus"
            | "mp4"
            | "m4v"
            | "mov"
            | "webm"
            | "mkv"
            | "avi"
            | "txt"
            | "md"
            | "markdown"
            | "log"
            | "csv"
            | "tsv"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "xml"
            | "rtf"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "epub"
    )
}

/// Shows `path` selected in its folder in the file manager (on Linux,
/// where no one way to select it exists, its folder opens).
///
/// # Errors
/// The file manager could not be started.
pub fn reveal(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new("explorer");
        command.raw_arg(selecting(path));
        launch(command)
    }
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("open");
        command.arg("-R").arg(native(path));
        launch(command)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        open_folder(path.parent().unwrap_or(path))
    }
}

/// What Explorer is told to show `path` selected in its folder. It reads
/// `/select,"path"` itself; a Windows path holds no quote.
#[cfg(target_os = "windows")]
fn selecting(path: &Path) -> String {
    format!("/select,\"{}\"", native(path).display())
}

/// Says that the app runs, where the installer looks (`AppMutex` in
/// `packaging/windows/atroxabot.iss`): a mutex of this name, held until the
/// process ends. Setup and the uninstaller then ask to quit the app first
/// instead of failing on a file that is in use.
#[cfg(target_os = "windows")]
pub fn mark_running() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(attributes: *const std::ffi::c_void, owned: i32, name: *const u16) -> *mut std::ffi::c_void;
    }
    let name = wide("AtroxaBot.Running");
    // SAFETY: the name is NUL-terminated UTF-16 that outlives the call, and
    // null attributes are allowed. The handle is kept open on purpose: the
    // mutex is to exist for as long as the process does.
    let _held = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
}

/// Puts the app in a job that ends every process it starts (agents' processes
/// and what they run) when the app ends, also when it crashed or was ended in
/// the Task Manager: an agent's turn never carries on alone. What is started
/// for the user goes through `atroxabot_core::process::spawn_lasting`, which
/// the job lets go.
///
/// # Errors
/// Windows refused the job; the app runs on without it.
#[cfg(target_os = "windows")]
pub fn tie_children() -> io::Result<()> {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
    }
    const KILL_ON_JOB_CLOSE: u32 = 0x2000;

    // Its handle is kept open on purpose: Windows closes it as the process ends, which ends the job.
    let job = new_job()?;
    limit_job(job, KILL_ON_JOB_CLOSE | BREAKAWAY_OK, 0)?;
    // SAFETY: both handles are valid; the current process' is a pseudo-handle that needs no closing.
    if unsafe { AssignProcessToJobObject(job, GetCurrentProcess()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The limit of a job that lets a process start another outside it (`JOB_OBJECT_LIMIT_BREAKAWAY_OK`).
#[cfg(target_os = "windows")]
pub const BREAKAWAY_OK: u32 = 0x0800;

/// A job without a name and without limits.
///
/// # Errors
/// Windows made none.
#[cfg(target_os = "windows")]
pub fn new_job() -> io::Result<Handle> {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> *mut c_void;
    }
    // SAFETY: null attributes and name are allowed.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() { Err(io::Error::last_os_error()) } else { Ok(job) }
}

/// Gives the open `job` the limits `flags`, instead of those it had, with `processors` for the one that says
/// on which its processes run.
///
/// # Errors
/// Windows refused them; the job keeps what it had.
#[cfg(target_os = "windows")]
pub fn limit_job(job: Handle, flags: u32, processors: usize) -> io::Result<()> {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default)]
    struct BasicLimits {
        per_process_user_time: i64,
        per_job_user_time: i64,
        flags: u32,
        minimum_working_set: usize,
        maximum_working_set: usize,
        active_processes: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }
    /// `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`.
    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimits {
        basic: BasicLimits,
        io: [u64; 6],
        process_memory: usize,
        job_memory: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const c_void, length: u32) -> i32;
    }
    const EXTENDED_LIMIT_INFORMATION: i32 = 9;

    let mut limits = ExtendedLimits::default();
    (limits.basic.flags, limits.basic.affinity) = (flags, processors);
    let size = u32::try_from(size_of::<ExtendedLimits>()).unwrap_or(u32::MAX);
    // SAFETY: the pointer is to a live `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` of `size` bytes.
    if unsafe { SetInformationJobObject(job, EXTENDED_LIMIT_INFORMATION, (&raw const limits).cast(), size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Shows a native error dialog with `title` and `message` and waits until
/// the user closes it. For failures the window cannot show (it failed to
/// start, or the app is crashing); safe from any thread. Does nothing where
/// no dialog helper is installed.
pub fn alert(title: &str, message: &str) {
    #[cfg(target_os = "windows")]
    {
        // `MessageBoxW` from user32, which every Windows GUI process loads.
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBoxW(owner: *mut std::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
        }
        /// `MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST`.
        const KIND: u32 = 0x10 | 0x1_0000 | 0x4_0000;
        let (text, caption) = (wide(message), wide(title));
        // SAFETY: both strings are NUL-terminated UTF-16 that outlive the
        // call, and a null owner is allowed.
        unsafe {
            MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), KIND);
        }
    }
    #[cfg(target_os = "macos")]
    {
        // The text goes in as arguments, never into the script itself.
        let mut command = Command::new("osascript");
        command.args([
            "-e",
            "on run argv",
            "-e",
            "display alert (item 1 of argv) message (item 2 of argv) as critical",
            "-e",
            "end run",
            title,
            message,
        ]);
        let _ = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut zenity = Command::new("zenity");
        zenity.args(["--error", "--no-markup", "--title", title, "--text", message]);
        let shown = zenity.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok();
        if !shown {
            let mut kdialog = Command::new("kdialog");
            kdialog.args(["--title", title, "--error", message]);
            let _ = kdialog.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
}

/// Has the system show a notification: `title`, under it `about` (may be empty) and `text`, with
/// a sound unless `silent`. Blocks until the helper that shows it is done, so call it on a worker
/// thread. Windows shows its own through the tray icon (`tray::Tray::notify`).
///
/// macOS shows it as Script Editor's, whose it is: a click on it cannot lead back here.
///
/// # Errors
/// The helper (`osascript`, or `notify-send` on Linux) is missing or refused.
#[cfg(not(target_os = "windows"))]
pub fn notify(title: &str, about: &str, text: &str, silent: bool) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut command = {
        // The text goes in as arguments, never into the script itself.
        let show = "display notification (item 3 of argv) with title (item 1 of argv) subtitle (item 2 of argv)";
        let show = if silent { show.to_owned() } else { format!("{show} sound name \"Glass\"") };
        let mut command = Command::new("osascript");
        command.args(["-e", "on run argv", "-e", &show, "-e", "end run", title, about, text]);
        command
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = {
        let body = if about.is_empty() { markup(text) } else { format!("{}\n{}", markup(about), markup(text)) };
        let sound = if silent { "boolean:suppress-sound:true" } else { "string:sound-name:message-new-instant" };
        let mut command = Command::new("notify-send");
        // The icon and the desktop entry are those `packaging/linux` installs.
        command.args(["--app-name=AtroxaBot", "--icon=atroxabot", "--hint=string:desktop-entry:atroxabot"]);
        command.args(["--hint", sound, "--", title, &body]);
        command
    };
    let status = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("the notification helper ended with {status}")))
    }
}

/// `text` as a notification's body on Linux, where most desktops read it as markup: what would be
/// a tag or an entity is written out, so that it shows as it was said.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code, reason = "only Linux's notifications are markup"))]
fn markup(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Keeps the computer from going to sleep by itself, for as long as it is switched on: the
/// screen may still go dark, and the user can still put the computer to sleep.
///
/// Windows is asked directly, on the thread that owns this (the request is the thread's, so
/// [`Awake::set`] must always be called from the same one). macOS and Linux run the program
/// they ship for it (`caffeinate`, `gnome-session-inhibit` or `systemd-inhibit`), which holds
/// the request for as long as it runs and ends when the app does, however that happens.
#[derive(Default)]
pub struct Awake {
    on: bool,
    /// The helper that holds the request.
    #[cfg(not(target_os = "windows"))]
    holder: Option<std::process::Child>,
}

impl Awake {
    /// Switches it `on` or off. Does nothing when it is so already.
    pub fn set(&mut self, on: bool) {
        if std::mem::replace(&mut self.on, on) == on {
            return;
        }
        #[cfg(target_os = "windows")]
        system_required(on);
        #[cfg(not(target_os = "windows"))]
        {
            // Without its input the helper ends by itself (Linux), or it is stopped (macOS).
            if let Some(mut holder) = self.holder.take() {
                drop(holder.stdin.take());
                if cfg!(target_os = "macos") {
                    let _ = holder.kill();
                }
                std::thread::spawn(move || holder.wait());
            }
            if on {
                self.holder = hold_awake()
                    .inspect_err(|e| crate::log::error(format!("cannot keep the computer awake: {e}")))
                    .ok();
            }
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// `ES_SYSTEM_REQUIRED`: the system is in use, so it does not go to sleep by itself.
#[cfg(target_os = "windows")]
const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;

/// Tells Windows whether this thread needs the system awake, until it is told otherwise.
/// Returns the state the thread had before.
#[cfg(target_os = "windows")]
fn system_required(required: bool) -> u32 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
    }
    /// The state lasts until it is set again.
    const ES_CONTINUOUS: u32 = 0x8000_0000;
    // SAFETY: takes flags only; the state it sets is this thread's and ends with it.
    unsafe { SetThreadExecutionState(if required { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }) }
}

/// Starts the program that keeps the computer awake while it runs.
#[cfg(not(target_os = "windows"))]
fn hold_awake() -> io::Result<std::process::Child> {
    #[cfg(target_os = "macos")]
    let mut command = {
        // It watches the app, and ends when the app does.
        let mut command = Command::new("caffeinate");
        command.args(["-i", "-w", &std::process::id().to_string()]).stdin(Stdio::null());
        command
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = {
        // Both hold the request while `cat` runs, which is until its input closes: when this
        // is switched off, or when the app is gone.
        let why = "Agents are working";
        let gnome =
            std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| desktop.to_ascii_uppercase().contains("GNOME"));
        let mut command = if gnome {
            // GNOME decides about sleep itself and does not ask systemd who objects.
            let mut command = Command::new("gnome-session-inhibit");
            command.args(["--inhibit", "suspend", "--app-id", "atroxabot", "--reason", why, "cat"]);
            command
        } else {
            let mut command = Command::new("systemd-inhibit");
            command.args(["--what=idle", "--who=AtroxaBot", "--mode=block"]).arg(format!("--why={why}")).arg("cat");
            command
        };
        command.stdin(Stdio::piped());
        command
    };
    command.stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Whether the system asks apps for less motion: Windows' "Animation effects" off, macOS' "Reduce
/// motion" on, or GNOME's "Enable animations" off. `false` when it cannot be told. Runs a helper
/// outside Windows, so call it on a worker thread.
#[must_use]
pub fn reduce_motion() -> bool {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SystemParametersInfoW(action: u32, param: u32, value: *mut std::ffi::c_void, ini: u32) -> i32;
        }
        /// `SPI_GETCLIENTAREAANIMATION`: whether animations within windows are on.
        const CLIENT_AREA_ANIMATION: u32 = 0x1042;
        let mut on: i32 = 1;
        // SAFETY: this action writes one BOOL through the pointer, which points at one.
        let read = unsafe { SystemParametersInfoW(CLIENT_AREA_ANIMATION, 0, (&raw mut on).cast(), 0) };
        read != 0 && on == 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        let (program, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
            ("defaults", &["read", "com.apple.universalaccess", "reduceMotion"])
        } else {
            ("gsettings", &["get", "org.gnome.desktop.interface", "enable-animations"])
        };
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null()).stderr(Stdio::null());
        command.output().is_ok_and(|output| output.status.success() && asks_less_motion(&output.stdout))
    }
}

/// Whether a setting's printed value asks for less motion: macOS' `reduceMotion` reads `1`, GNOME's
/// `enable-animations` reads `false`.
#[cfg_attr(target_os = "windows", allow(dead_code, reason = "Windows asks the system directly"))]
fn asks_less_motion(printed: &[u8]) -> bool {
    matches!(String::from_utf8_lossy(printed).trim(), "1" | "false")
}

/// Runs a picker helper and returns the non-empty lines it printed.
fn run_picker(mut command: Command) -> io::Result<Vec<String>> {
    let output = no_window(&mut command).stdin(Stdio::null()).stderr(Stdio::null()).output()?;
    // A cancelled dialog exits non-zero or prints nothing; both mean "none".
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

/// PowerShell prelude: an invisible topmost owner so the dialog appears in
/// front of our window, and UTF-8 output.
const PS_PRELUDE: &str = "Add-Type -AssemblyName System.Windows.Forms; \
    [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
    $owner = New-Object System.Windows.Forms.Form -Property @{TopMost = $true; ShowInTaskbar = $false; Opacity = 0}; \
    $owner.Show(); $owner.Activate();";

/// Runs `script` in PowerShell with `vars` in its environment. Text that is
/// not ours goes in as a variable, never into the script.
fn powershell(script: &str, vars: &[(&str, &str)]) -> io::Result<Vec<String>> {
    // Windows PowerShell 5 is always present as a fallback for PowerShell 7.
    let run = |program: &str| {
        let mut command = Command::new(program);
        command.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &format!("{PS_PRELUDE} {script}")]);
        command.envs(vars.iter().copied());
        run_picker(command)
    };
    run("pwsh").or_else(|_| run("powershell"))
}

/// Kinds of file a picker offers: a name and the extensions, without dots.
pub type Filter<'a> = (&'a str, &'a [&'a str]);

/// The portrait picker's file types.
const IMAGES: Filter<'static> = ("Images", &["png", "jpg", "jpeg", "webp"]);

/// Asks the user for a PNG, JPEG or WebP image. `None` when cancelled.
///
/// # Errors
/// No dialog helper could be started.
pub fn pick_image() -> io::Result<Option<PathBuf>> {
    Ok(pick_files("Choose a picture", IMAGES, false)?.into_iter().next())
}

/// The files on the clipboard, for a paste that is not text: files copied
/// in the file manager, or else a copied picture, which is saved as a PNG
/// at `picture`. None when the clipboard holds neither.
///
/// # Errors
/// No helper could be started, or the picture could not be written.
// ponytail: copied files are only read on Windows; elsewhere only a copied picture is.
pub fn clipboard_files(picture: &Path) -> io::Result<Vec<PathBuf>> {
    // Windows is asked directly: a helper takes a second or two to start and
    // takes the keyboard from the window meanwhile.
    #[cfg(target_os = "windows")]
    if let Some(files) = clipboard_native(picture)? {
        return Ok(files);
    }
    let out = picture.display().to_string();
    let lines = if cfg!(target_os = "windows") {
        let script = "Add-Type -AssemblyName System.Drawing; $c = [System.Windows.Forms.Clipboard]; \
            if ($c::ContainsFileDropList()) { $c::GetFileDropList() } \
            elseif ($c::ContainsImage()) { $c::GetImage().Save($env:ATROXABOT_OUT, [System.Drawing.Imaging.ImageFormat]::Png); \
            $env:ATROXABOT_OUT }";
        powershell(script, &[("ATROXABOT_OUT", &out)])?
    } else if cfg!(target_os = "macos") {
        let script = "try\n\
            set png to (the clipboard as «class PNGf»)\n\
            set f to open for access (POSIX file (item 1 of argv)) with write permission\n\
            write png to f\n\
            close access f\n\
            return item 1 of argv\n\
            end try\n\
            return \"\"";
        let mut command = Command::new("osascript");
        command.args(["-e", "on run argv", "-e", script, "-e", "end run", &out]);
        run_picker(command)?
    } else {
        // Wayland's clipboard first, then X11's.
        let bytes = |program: &str, args: &[&str]| {
            let output = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
            Some(output.stdout).filter(|bytes| output.status.success() && !bytes.is_empty())
        };
        let png = bytes("wl-paste", &["--type", "image/png"])
            .or_else(|| bytes("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"]));
        match png {
            Some(png) => {
                std::fs::write(picture, png)?;
                vec![out]
            }
            None => Vec::new(),
        }
    };
    Ok(lines.into_iter().map(PathBuf::from).collect())
}

/// What the Windows clipboard holds that is not text, read from it
/// directly: copied files, or else a copied picture, saved as a PNG at
/// `picture`; nothing when it holds neither. `None` when its picture is a
/// bitmap of a kind [`dib_rgb`] does not read, which is left to PowerShell.
#[cfg(target_os = "windows")]
fn clipboard_native(picture: &Path) -> io::Result<Option<Vec<PathBuf>>> {
    let copied = arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get().file_list()).unwrap_or_default();
    if !copied.is_empty() {
        return Ok(Some(copied));
    }
    match win_clipboard::picture() {
        None => Ok(Some(Vec::new())),
        // A PNG as its copier wrote it: its transparency included.
        Some(win_clipboard::Picture::Png(png)) => {
            std::fs::write(picture, png)?;
            Ok(Some(vec![picture.to_path_buf()]))
        }
        Some(win_clipboard::Picture::Bitmap(dib)) => {
            let Some((rgb, width, height)) = dib_rgb(&dib) else { return Ok(None) };
            let mut encoder = png::Encoder::new(io::BufWriter::new(std::fs::File::create(picture)?), width, height);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().map_err(io::Error::other)?;
            writer.write_image_data(&rgb).map_err(io::Error::other)?;
            writer.finish().map_err(io::Error::other)?;
            Ok(Some(vec![picture.to_path_buf()]))
        }
    }
}

/// A clipboard bitmap (`CF_DIB`: a `BITMAPINFOHEADER` or a later header,
/// then the pixels) as opaque RGB, with its width and height. It reads what
/// screenshots and copied pictures are: 24 or 32 bits a pixel, uncompressed,
/// blue first. `None` for anything else, and for data shorter than its
/// header says. The fourth byte of a pixel is not read: it is rarely alpha,
/// and a copier that has transparency offers a PNG beside the bitmap.
#[cfg(target_os = "windows")]
fn dib_rgb(dib: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let field = |at: usize| dib.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let header = field(0)? as usize;
    let (width, height) = (field(4)?.cast_signed(), field(8)?.cast_signed());
    // Planes in the low half, bits a pixel in the high one.
    let bits = (field(12)? >> 16) as usize;
    if header < 40 || width <= 0 || height == 0 || !matches!(bits, 24 | 32) {
        return None;
    }
    // Uncompressed, or `BI_BITFIELDS` naming the same order of bytes. Its three masks follow a
    // 40-byte header and are fields of a longer one, at the same place either way.
    let masks = match field(16)? {
        0 => 0,
        3 if bits == 32 && (field(40)?, field(44)?, field(48)?) == (0x00FF_0000, 0x0000_FF00, 0x0000_00FF) => {
            if header == 40 { 12 } else { 0 }
        }
        _ => return None,
    };
    let (w, h) = (usize::try_from(width).ok()?, usize::try_from(height.unsigned_abs()).ok()?);
    // A colour table may sit before the pixels even when they do not index it.
    let table = usize::try_from(field(32)?).ok()?.checked_mul(4)?;
    let start = header.checked_add(masks)?.checked_add(table)?;
    // Rows are padded to four bytes.
    let stride = w.checked_mul(bits)?.checked_add(31)? / 32 * 4;
    let pixels = dib.get(start..start.checked_add(stride.checked_mul(h)?)?)?;
    let step = bits / 8;
    let mut rgb = Vec::with_capacity(w * h * 3);
    for row in 0..h {
        // The bottom row comes first, unless the height is negative.
        let line = if height > 0 { h - 1 - row } else { row } * stride;
        for pixel in pixels[line..line + w * step].chunks_exact(step) {
            rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
    }
    Some((rgb, u32::try_from(w).ok()?, u32::try_from(h).ok()?))
}

/// The clipboard's picture, through Win32: `user32` and `kernel32`, which
/// every Windows GUI process loads.
#[cfg(target_os = "windows")]
mod win_clipboard {
    use std::time::Duration;

    use crate::win32::{
        CloseClipboard, GetClipboardData, GlobalLock, GlobalSize, GlobalUnlock, OpenClipboard,
        RegisterClipboardFormatW, wide,
    };

    /// A device-independent bitmap: what Windows makes of any copied picture.
    const CF_DIB: u32 = 8;

    /// A picture as the clipboard holds it.
    pub enum Picture {
        /// A PNG file's bytes: browsers, image editors and the snipping tool offer one.
        Png(Vec<u8>),
        /// A `CF_DIB` bitmap: a header, then the pixels.
        Bitmap(Vec<u8>),
    }

    /// The picture on the clipboard, if it holds one (and no other program
    /// is holding the clipboard open for longer than a moment).
    pub fn picture() -> Option<Picture> {
        let opened = (0..5).any(|attempt| {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(10));
            }
            // SAFETY: a null owner is allowed; it ties the open clipboard to this thread.
            unsafe { OpenClipboard(std::ptr::null_mut()) != 0 }
        });
        if !opened {
            return None;
        }
        let name = wide("PNG");
        // SAFETY: the name is NUL-terminated UTF-16 that outlives the call, and the clipboard is
        // open on this thread from here until it is closed, as `data` needs.
        unsafe {
            let png = RegisterClipboardFormatW(name.as_ptr());
            let found = data(png).map(Picture::Png).or_else(|| data(CF_DIB).map(Picture::Bitmap));
            CloseClipboard();
            found
        }
    }

    /// A copy of what the clipboard holds in `format`, if anything.
    ///
    /// # Safety
    /// This thread must have the clipboard open, and `format` must be one
    /// whose data is a global memory block (`CF_DIB` and registered formats are).
    unsafe fn data(format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open (the caller's promise), so the handle stays the
        // clipboard's and valid until it is closed; a null one is checked for.
        let memory = unsafe { GetClipboardData(format) };
        if memory.is_null() {
            return None;
        }
        // SAFETY: `memory` is a global memory block (the caller's promise). While it is locked,
        // `bytes` points to at least `GlobalSize` readable bytes, which are copied before the unlock.
        unsafe {
            let bytes = GlobalLock(memory).cast::<u8>();
            if bytes.is_null() {
                return None;
            }
            let copy = std::slice::from_raw_parts(bytes, GlobalSize(memory)).to_vec();
            GlobalUnlock(memory);
            Some(copy)
        }
    }
}

/// Asks the user for files of any kind; none when cancelled.
///
/// # Errors
/// No dialog helper could be started.
pub fn pick_any(title: &str) -> io::Result<Vec<PathBuf>> {
    pick_files(title, ("All files", &["*"]), true)
}

/// Asks the user for files of the kinds `filter` names (several when
/// `multiple`); none when cancelled.
///
/// # Errors
/// No dialog helper could be started.
pub fn pick_files(title: &str, (kind, extensions): Filter<'_>, multiple: bool) -> io::Result<Vec<PathBuf>> {
    let lines = if cfg!(target_os = "windows") {
        let filter = format!("{kind}|{}", extensions.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";"));
        let multiple = if multiple { "$true" } else { "$false" };
        powershell(
            &format!(
                "$d = New-Object System.Windows.Forms.OpenFileDialog -Property @{{Title = $env:ATROXABOT_TITLE; Filter = $env:ATROXABOT_FILTER; Multiselect = {multiple}}}; \
                 if ($d.ShowDialog($owner) -eq 'OK') {{ $d.FileNames }}"
            ),
            &[("ATROXABOT_TITLE", title), ("ATROXABOT_FILTER", &filter)],
        )?
    } else if cfg!(target_os = "macos") {
        // Type identifiers, from our own list only: never text from elsewhere.
        let types: Vec<String> = extensions.iter().map(|e| format!("\"{}\"", uti(e))).collect();
        let several = if multiple { " with multiple selections allowed" } else { "" };
        let script = format!(
            "set picked to choose file with prompt (item 1 of argv) of type {{{}}}{several}\n\
             if class of picked is not list then set picked to {{picked}}\n\
             set out to \"\"\n\
             repeat with f in picked\n\
             set out to out & POSIX path of f & linefeed\n\
             end repeat\n\
             return out",
            types.join(", ")
        );
        let mut command = Command::new("osascript");
        command.args(["-e", "on run argv", "-e", &script, "-e", "end run", title]);
        run_picker(command)?
    } else {
        // Any file at all includes those without an extension.
        let pattern = |e: &&str| if *e == "*" { "*".to_owned() } else { format!("*.{e}") };
        let patterns: Vec<String> = extensions.iter().map(pattern).collect();
        let mut command = Command::new("zenity");
        command.args([
            "--file-selection",
            &format!("--title={title}"),
            &format!("--file-filter={kind} | {}", patterns.join(" ")),
        ]);
        if multiple {
            command.args(["--multiple", "--separator=\n"]);
        }
        run_picker(command).or_else(|_| {
            let mut command = Command::new("kdialog");
            command.args(["--getopenfilename", ".", &format!("{}|{kind}", patterns.join(" ")), "--title", title]);
            if multiple {
                command.args(["--multiple", "--separate-output"]);
            }
            run_picker(command)
        })?
    };
    Ok(lines.into_iter().map(PathBuf::from).collect())
}

/// macOS's type identifier for a file extension.
fn uti(extension: &str) -> &'static str {
    match extension {
        "png" => "public.png",
        "jpg" | "jpeg" => "public.jpeg",
        "webp" => "org.webmproject.webp",
        "json" => "public.json",
        _ => "public.data",
    }
}

/// Makes the folder picker `$d` in PowerShell. Windows PowerShell 5's cannot have the title at its top.
const FOLDER_DIALOG: &str = "$d = New-Object System.Windows.Forms.FolderBrowserDialog -Property @{Description = $env:ATROXABOT_TITLE}; \
    if ($d.PSObject.Properties['UseDescriptionForTitle']) { $d.UseDescriptionForTitle = $true };";

/// Asks the user for a folder. `None` when cancelled.
///
/// # Errors
/// No dialog helper could be started.
pub fn pick_folder(title: &str) -> io::Result<Option<PathBuf>> {
    let lines = if cfg!(target_os = "windows") {
        powershell(
            &format!("{FOLDER_DIALOG} if ($d.ShowDialog($owner) -eq 'OK') {{ $d.SelectedPath }}"),
            &[("ATROXABOT_TITLE", title)],
        )?
    } else if cfg!(target_os = "macos") {
        // The title goes in as an argument, never into the script itself.
        let script = "return POSIX path of (choose folder with prompt (item 1 of argv))";
        let mut command = Command::new("osascript");
        command.args(["-e", "on run argv", "-e", script, "-e", "end run", title]);
        run_picker(command)?
    } else {
        let mut command = Command::new("zenity");
        command.args(["--file-selection", "--directory", &format!("--title={title}")]);
        run_picker(command).or_else(|_| {
            let mut command = Command::new("kdialog");
            command.args(["--getexistingdirectory", ".", "--title", title]);
            run_picker(command)
        })?
    };
    Ok(lines.into_iter().next().map(PathBuf::from))
}

/// Runs `program` with `args` in a terminal window the user sees and can
/// type in, with `env` added to the app's environment. `title` names the
/// window where the system lets it be named (Windows).
///
/// # Errors
/// No terminal could be started.
pub fn run_in_terminal(title: &str, program: &Path, args: &[String], env: &[(String, String)]) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // `start` opens a console of its own and `cmd /K` keeps it open afterwards. `start` takes its
        // first quoted argument as the window's title and its first unquoted one as the program, so the
        // title goes in quoted, with nothing in it that could end the quotes or be read by `cmd`.
        let title: String = title.chars().filter(|c| c.is_alphanumeric() || " .-".contains(*c)).collect();
        let mut command = Command::new("cmd");
        command.args(["/C", "start"]).raw_arg(format!("\"{title}\"")).args(["cmd", "/K"]);
        // A line that begins with a quote and holds more than that one pair has `cmd` drop its first quote
        // and its last: a program in a folder with a space in its name, with an argument that has one too
        // (both under a user folder such as `C:\Users\Ada Lovelace`). `call` before it keeps them all.
        if program.to_string_lossy().contains(char::is_whitespace) {
            command.arg("call");
        }
        command.arg(program).args(args);
        command.envs(env.iter().map(|(name, value)| (name.as_str(), value.as_str())));
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // The terminal is the user's: it stays when the app ends.
        atroxabot_core::process::spawn_lasting(&mut command, 0).map(drop)
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        run_in_unix_terminal(program, args, env)
    }
}

/// [`run_in_terminal`] on macOS and Linux.
#[cfg(not(windows))]
fn run_in_unix_terminal(program: &Path, args: &[String], env: &[(String, String)]) -> io::Result<()> {
    // One shell line: the variables, the program and its arguments, each quoted.
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    let mut line = String::new();
    for (name, value) in env {
        line.push_str(name);
        line.push('=');
        line.push_str(&quote(value));
        line.push(' ');
    }
    line.push_str(&quote(&program.to_string_lossy()));
    for arg in args {
        line.push(' ');
        line.push_str(&quote(arg));
    }
    if cfg!(target_os = "macos") {
        // The line goes in as an argument, never into the script itself.
        let mut command = Command::new("osascript");
        command.args([
            "-e",
            "on run argv",
            "-e",
            "tell application \"Terminal\" to do script (item 1 of argv)",
            "-e",
            "tell application \"Terminal\" to activate",
            "-e",
            "end run",
            &line,
        ]);
        return launch(command);
    }
    line.push_str("; echo; echo 'You can close this window.'; read -r _");
    let terminals: [(&str, &[&str]); 4] =
        [("x-terminal-emulator", &["-e"]), ("gnome-terminal", &["--"]), ("konsole", &["-e"]), ("xterm", &["-e"])];
    open_terminal(&terminals, &line)
}

/// Has the first of `terminals` that is installed (each a program, and what it takes before a command)
/// run the shell `line`.
#[cfg(not(windows))]
fn open_terminal(terminals: &[(&str, &[&str])], line: &str) -> io::Result<()> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no terminal emulator found");
    for (terminal, flag) in terminals {
        let mut command = Command::new(terminal);
        command.args(*flag).args(["sh", "-c", line]);
        // Waited for on a thread of its own: closed, it would otherwise stay a zombie for as long as the app runs.
        match launch(command) {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The moment this computer's clock shows (or will, or did) `written`, a local time written as Unix seconds as if
/// it were UTC, in real Unix seconds: summer time counts as it does on that day. `None` where that cannot be
/// told; elsewhere than on Windows nothing asks, as a tool there can be told to write its times in UTC.
#[cfg(target_os = "windows")]
pub fn from_local(written: u64) -> Option<u64> {
    use std::ffi::c_void;

    /// 100-nanosecond steps since 1601.
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    /// `SYSTEMTIME`: a date and a time of day, in eight numbers.
    type SystemTime = [u16; 8];
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FileTimeToSystemTime(time: *const FileTime, out: *mut SystemTime) -> i32;
        fn TzSpecificLocalTimeToSystemTime(zone: *const c_void, local: *const SystemTime, out: *mut SystemTime) -> i32;
        fn SystemTimeToFileTime(time: *const SystemTime, out: *mut FileTime) -> i32;
    }
    /// The seconds from 1601 to 1970.
    const EPOCH: u64 = 11_644_473_600;
    const STEPS: u64 = 10_000_000;

    let steps = written.checked_add(EPOCH)?.checked_mul(STEPS)?;
    let from = FileTime { low: steps as u32, high: (steps >> 32) as u32 };
    let (mut local, mut utc, mut to) = (SystemTime::default(), SystemTime::default(), FileTime::default());
    // SAFETY: every pointer is to a live value of the layout the call takes; a null zone is the one in use.
    let told = unsafe {
        FileTimeToSystemTime(&raw const from, &raw mut local) != 0
            && TzSpecificLocalTimeToSystemTime(std::ptr::null(), &raw const local, &raw mut utc) != 0
            && SystemTimeToFileTime(&raw const utc, &raw mut to) != 0
    };
    let steps = (u64::from(to.high) << 32) | u64::from(to.low);
    if told { (steps / STEPS).checked_sub(EPOCH) } else { None }
}

/// See the one for Windows.
#[cfg(not(target_os = "windows"))]
pub fn from_local(_written: u64) -> Option<u64> {
    None
}

#[cfg(test)]
mod telling {
    use super::*;

    #[test]
    fn what_was_said_is_never_markup() {
        assert_eq!(
            markup("a <b>bold</b> & <img src=x> claim"),
            "a &lt;b&gt;bold&lt;/b&gt; &amp; &lt;img src=x&gt; claim"
        );
        assert_eq!(markup("&amp;"), "&amp;amp;");
    }

    #[test]
    fn staying_awake_is_switched_once_and_ends_with_its_owner() {
        let mut awake = Awake::default();
        awake.set(false);
        assert!(!awake.on);
        awake.set(true);
        awake.set(true);
        assert!(awake.on);
        // Windows says what the thread asked for before: the system, while it is on.
        #[cfg(windows)]
        {
            assert_ne!(system_required(true) & ES_SYSTEM_REQUIRED, 0, "on, Windows is asked to stay awake");
            awake.set(false);
            assert_eq!(system_required(false) & ES_SYSTEM_REQUIRED, 0, "off, it is asked no longer");
            awake.set(true);
            drop(awake);
            assert_eq!(system_required(false) & ES_SYSTEM_REQUIRED, 0, "dropped, neither");
        }
        #[cfg(not(windows))]
        {
            awake.set(false);
            assert!(awake.holder.is_none(), "off, nothing holds the request");
        }
    }
}

#[cfg(test)]
mod opening {
    use super::*;

    #[test]
    fn only_what_shows_opens_itself() {
        for shown in ["a/page.html", "Shot.PNG", "notes.md", "report.pdf", "sheet.xlsx", "data.json"] {
            assert!(opens_itself(Path::new(shown)), "{shown}");
        }
        for run in [
            "setup.exe",
            "go.bat",
            "x.cmd",
            "x.ps1",
            "x.sh",
            "x.lnk",
            "x.js",
            "x.py",
            "x.app",
            "x.docm",
            "x.xls",
            "x.desktop",
            "x.url",
            "README",
            ".html.exe",
        ] {
            assert!(!opens_itself(Path::new(run)), "{run}");
        }
    }

    /// A link in a reply names a file the way its agent writes paths. Explorer opened the
    /// Documents folder for every one of these.
    #[cfg(target_os = "windows")]
    #[test]
    fn explorer_is_handed_a_path_it_reads() {
        for (written, read) in [
            (r"C:\project\Docs/plan.md", r"C:\project\Docs\plan.md"),
            ("C:/project/Docs/plan.md", r"C:\project\Docs\plan.md"),
            (r"C:\project\.\Docs\..\plan.md", r"C:\project\plan.md"),
            (r"C:\project\a folder, with a comma/plan.md", r"C:\project\a folder, with a comma\plan.md"),
            (r"\\?\C:\project\Docs\plan.md", r"C:\project\Docs\plan.md"),
            (r"\\?\C:\", r"C:\"),
            (r"C:\project\Docs\plan.md", r"C:\project\Docs\plan.md"),
        ] {
            assert_eq!(native(Path::new(written)), PathBuf::from(read), "{written}");
            assert_eq!(native(Path::new(written)).to_str(), Some(read), "{written}");
            assert_eq!(selecting(Path::new(written)), format!("/select,\"{read}\""), "{written}");
            let command = opening(Path::new(written));
            assert_eq!(command.get_program(), "explorer");
            assert_eq!(command.get_args().collect::<Vec<_>>(), [std::ffi::OsStr::new(read)], "{written}");
        }
        // One named from where the app runs is said in full.
        let full = native(Path::new("docs/plan.md"));
        assert!(full.is_absolute() && !full.to_string_lossy().contains('/'), "{}", full.display());
    }

    /// Elsewhere a path is only made whole: `..` may lead through a link there.
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn a_path_is_said_in_full() {
        assert_eq!(native(Path::new("/project/docs/./plan.md")), PathBuf::from("/project/docs/plan.md"));
        assert_eq!(native(Path::new("/project/docs/../plan.md")), PathBuf::from("/project/docs/../plan.md"));
        assert!(native(Path::new("docs/plan.md")).is_absolute());
        let command = opening(Path::new("/project/docs/./plan.md"));
        assert_eq!(command.get_args().collect::<Vec<_>>(), [std::ffi::OsStr::new("/project/docs/plan.md")]);
    }
}

#[cfg(test)]
mod motion {
    use super::*;

    #[test]
    fn less_motion_is_read_from_what_the_setting_prints() {
        assert!(asks_less_motion(b"1\n"));
        assert!(asks_less_motion(b"false\n"));
        assert!(!asks_less_motion(b"0\n"));
        assert!(!asks_less_motion(b"true\n"));
        assert!(!asks_less_motion(b""));
        assert!(!asks_less_motion(&[0xFF, 0xFE]));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod terminal {
    use super::*;

    /// Whether a process named `name` is there, running or ended and not waited for: one that ended
    /// keeps its name until it is.
    fn exists(name: &str) -> bool {
        let named = format!("({name})");
        let Ok(processes) = std::fs::read_dir("/proc") else { return false };
        processes
            .flatten()
            .filter_map(|process| std::fs::read_to_string(process.path().join("stat")).ok())
            .any(|stat| stat.contains(&named))
    }

    #[test]
    fn a_terminal_that_was_closed_is_not_left_a_zombie() {
        // A terminal that closes at once: the shell, under a name nothing else has.
        let name = format!("atxterm-{}", std::process::id());
        let dir = std::env::temp_dir().join(format!("atroxabot-terminal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let terminal = dir.join(&name);
        std::os::unix::fs::symlink("/bin/sh", &terminal).expect("a link");
        let terminals: [(&str, &[&str]); 2] =
            [("atroxabot-no-such-terminal", &["-e"]), (&terminal.to_string_lossy(), &["-c", "exit 0"])];
        let opened = open_terminal(&terminals, "true");
        let mut left = true;
        for _ in 0..100 {
            left = exists(&name);
            if !left {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = std::fs::remove_dir_all(&dir);
        opened.expect("the first one that is there is started");
        assert!(!left, "it ended and nothing waited for it");
    }
}

#[cfg(all(test, windows))]
mod clock {
    use super::from_local;

    #[test]
    fn a_local_time_is_told_as_its_own_day_has_it() {
        // Noon on a day in winter and on one in summer, wherever this computer is: no zone is further from UTC
        // than 14 hours, and all are off it by whole quarters of an hour.
        for noon in [1_798_027_200_u64, 1_782_302_400] {
            let real = from_local(noon).expect("told");
            assert!(real.abs_diff(noon) <= 14 * 3_600 && real.abs_diff(noon).is_multiple_of(900), "{noon}: {real}");
            assert_eq!(from_local(noon + 60), Some(real + 60));
        }
        assert_eq!(from_local(u64::MAX), None);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Windows PowerShell 5 is all a Windows has that nobody added PowerShell 7 to.
    #[cfg(target_os = "windows")]
    #[test]
    fn the_folder_picker_is_made_in_windows_powershell_too() {
        let script = format!("Add-Type -AssemblyName System.Windows.Forms; {FOLDER_DIALOG} $d.Description");
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &script]);
        command.env("ATROXABOT_TITLE", "Choose a folder");
        assert_eq!(run_picker(command).expect("PowerShell is there"), ["Choose a folder"]);
    }

    /// Whether a process with `pid` runs.
    #[cfg(target_os = "windows")]
    fn runs(pid: &str) -> bool {
        let mut tasklist = Command::new("tasklist");
        tasklist.args(["/NH", "/FI", &format!("PID eq {pid}")]);
        let output = no_window(&mut tasklist).output().expect("tasklist");
        String::from_utf8_lossy(&output.stdout).split_whitespace().any(|word| word == pid)
    }

    /// In a process of its own (the test runs itself again), the app's job
    /// ends what it started when it ends, and leaves what is the user's.
    #[test]
    #[cfg(target_os = "windows")]
    #[expect(clippy::zombie_processes, reason = "the children are to outlive the process that started them")]
    fn what_the_app_starts_ends_with_it_and_what_is_the_users_stays() {
        let wait = || {
            let mut ping = Command::new("ping");
            ping.args(["-n", "60", "127.0.0.1"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            ping
        };
        // The pids go through a file: the children hold on to whatever pipe the test's output is.
        if let Some(file) = std::env::var_os("ATROXABOT_JOB_TEST") {
            tie_children().expect("the job");
            // Started as what runs for an agent is, so in the job of `cores` inside the app's.
            crate::cores::start();
            let tied = atroxabot_core::process::spawn(no_window(&mut wait())).expect("a child");
            let lasting =
                atroxabot_core::process::spawn_lasting(&mut wait(), CREATE_NO_WINDOW).expect("a lasting child");
            std::fs::write(file, format!("tied={} lasting={}", tied.id(), lasting.id())).expect("the pids");
            return;
        }
        let file = std::env::temp_dir().join(format!("atroxabot-job-test-{}.txt", std::process::id()));
        let test = "platform::tests::what_the_app_starts_ends_with_it_and_what_is_the_users_stays";
        let mut again = Command::new(std::env::current_exe().expect("the test"));
        again.args(["--exact", test, "--nocapture", "--test-threads=1"]).env("ATROXABOT_JOB_TEST", &file);
        again.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        no_window(&mut again).status().expect("the test again");
        let printed = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        let pid = |name: &str| {
            let found = printed.split_whitespace().find_map(|word| word.strip_prefix(&format!("{name}=")));
            found.expect("its pid").to_owned()
        };
        let (tied, lasting) = (pid("tied"), pid("lasting"));
        std::thread::sleep(std::time::Duration::from_millis(500));
        let (tied_runs, lasting_runs) = (runs(&tied), runs(&lasting));
        let _ = Command::new("taskkill").args(["/F", "/PID", &lasting]).output();
        assert!(!tied_runs, "the process it started ended with it");
        assert!(lasting_runs, "the user's process stays");
    }

    /// Opens a real console window for a moment: `cargo test -p atroxabot terminal -- --ignored`.
    #[test]
    #[ignore = "opens a console window"]
    fn a_terminal_runs_the_program_with_the_environment() {
        let out = std::env::temp_dir().join(format!("atroxabot-terminal-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&out);
        // The program is `cmd` itself, writing a variable it was given and closing its window again.
        let args = ["/C".to_owned(), format!("echo %ATROXABOT_TEST%>{} & exit", out.display())];
        let env = [("ATROXABOT_TEST".to_owned(), "it works".to_owned())];
        run_in_terminal("AtroxaBot test", Path::new("cmd.exe"), &args, &env).unwrap();
        let mut written = String::new();
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            written = std::fs::read_to_string(&out).unwrap_or_default();
            if !written.is_empty() {
                break;
            }
        }
        // The console `cmd /K` keeps open is closed again: that one process, found by the file it
        // was told to write. Never by window title, which a terminal with tabs shares with other tabs.
        let marker = out.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
        let script = format!(
            "Get-CimInstance Win32_Process -Filter \"Name='cmd.exe'\" | Where-Object {{ $_.CommandLine -like '*{marker}*' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force }}"
        );
        let _ = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output();
        let _ = std::fs::remove_file(&out);
        assert_eq!(written.trim(), "it works", "the program ran in the terminal, with the variable");
    }

    /// A program in a folder with a space in its name runs with an argument that has one too, as a
    /// sign-in does for a user whose folder has one: `cargo test -p atroxabot spaced -- --ignored`.
    #[test]
    #[ignore = "opens a console window"]
    fn a_spaced_program_runs_with_a_spaced_argument() {
        let dir = std::env::temp_dir().join(format!("atroxabot spaced {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The program is a script here, which `cmd` runs as it runs a binary; it writes what it was given.
        let (program, out) = (dir.join("say it.cmd"), dir.join("it said.txt"));
        std::fs::write(&program, "@echo off\r\n>%2 echo %~1\r\nexit\r\n").unwrap();
        let args = ["it works".to_owned(), out.to_string_lossy().into_owned()];
        run_in_terminal("Spaced test", &program, &args, &[]).unwrap();
        let mut written = String::new();
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            written = std::fs::read_to_string(&out).unwrap_or_default();
            if !written.is_empty() {
                break;
            }
        }
        // The console `cmd /K` keeps open is closed again, found by the folder it was told of.
        let marker = dir.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let script = format!(
            "Get-CimInstance Win32_Process -Filter \"Name='cmd.exe'\" | Where-Object {{ $_.CommandLine -like '*{marker}*' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force }}"
        );
        let _ = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(written.trim(), "it works", "the program ran, with its argument whole");
    }

    /// An installer's one-line command (a PowerShell pipe, as `irm … | iex` is) gets through the
    /// terminal's `cmd` whole: `cargo test -p atroxabot installer_line -- --ignored`.
    #[test]
    #[ignore = "opens a console window"]
    fn an_installer_line_runs_whole_in_a_terminal() {
        let out = std::env::temp_dir().join(format!("atroxabot-installer-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let line = format!("'it works' | Out-File -Encoding ascii -FilePath '{}'", out.display());
        let command = atroxabot_core::TerminalCommand::shell_line(&line, "");
        run_in_terminal("Install test", &command.program, &command.args, &command.env).unwrap();
        let mut written = String::new();
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            written = std::fs::read_to_string(&out).unwrap_or_default();
            if !written.is_empty() {
                break;
            }
        }
        // The console `cmd /K` keeps open is closed again, found by the file it was told to write.
        let marker = out.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
        let script = format!(
            "Get-CimInstance Win32_Process -Filter \"Name='cmd.exe'\" | Where-Object {{ $_.CommandLine -like '*{marker}*' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force }}"
        );
        let _ = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output();
        let _ = std::fs::remove_file(&out);
        assert_eq!(written.trim(), "it works", "the pipe ran in PowerShell, not in cmd");
    }

    /// A `BITMAPINFOHEADER` for `width` by `height` at `bits` a pixel, compressed as `compression` says.
    fn dib_header(width: i32, height: i32, bits: u16, compression: u32) -> Vec<u8> {
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&width.to_le_bytes());
        dib.extend_from_slice(&height.to_le_bytes());
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&bits.to_le_bytes());
        dib.extend_from_slice(&compression.to_le_bytes());
        dib.extend_from_slice(&[0; 20]);
        dib
    }

    #[test]
    fn a_clipboard_bitmap_becomes_rgb_and_a_broken_one_nothing() {
        // Two by two at 24 bits: blue first, the bottom row first, rows padded to four bytes.
        let mut dib = dib_header(2, 2, 24, 0);
        dib.extend_from_slice(&[1, 2, 3, 4, 5, 6, 0, 0]);
        dib.extend_from_slice(&[7, 8, 9, 10, 11, 12, 0, 0]);
        assert_eq!(dib_rgb(&dib), Some((vec![9, 8, 7, 12, 11, 10, 3, 2, 1, 6, 5, 4], 2, 2)));
        // At 32 bits, the top row first, with the masks that name the usual order.
        let mut dib = dib_header(1, -2, 32, 3);
        for mask in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF] {
            dib.extend_from_slice(&mask.to_le_bytes());
        }
        dib.extend_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(dib_rgb(&dib), Some((vec![3, 2, 1, 6, 5, 4], 1, 2)));
        // Other masks, a palette, pixels that are not all there, a size no memory holds: nothing.
        let mut odd = dib.clone();
        odd[40] = 0xFF;
        assert_eq!(dib_rgb(&odd), None);
        assert_eq!(dib_rgb(&dib_header(2, 2, 8, 0)), None);
        assert_eq!(dib_rgb(&dib[..dib.len() - 1]), None);
        assert_eq!(dib_rgb(&dib_header(i32::MAX, i32::MIN, 32, 0)), None);
        assert_eq!(dib_rgb(&dib_header(0, 1, 24, 0)), None);
        assert_eq!(dib_rgb(&[40, 0, 0]), None);
        assert_eq!(dib_rgb(&[]), None);
    }

    /// Reads the picture that is on the real clipboard (copy one first: a screenshot will do)
    /// and leaves the clipboard as it is: `cargo test -p atroxabot clipboard -- --ignored --nocapture`.
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "needs a picture on the clipboard"]
    fn a_copied_picture_is_read_without_a_helper() {
        let out = std::env::temp_dir().join(format!("atroxabot-clipboard-{}.png", std::process::id()));
        let started = std::time::Instant::now();
        let files = clipboard_native(&out).unwrap();
        let took = started.elapsed();
        assert_eq!(files, Some(vec![out.clone()]), "copy a picture first");
        let decoded = atroxabot_core::picture::decode_png(&std::fs::read(&out).unwrap());
        let _ = std::fs::remove_file(&out);
        let (rgba, width, height) = decoded.unwrap();
        assert!(width > 0 && height > 0 && rgba.len() == (width * height * 4) as usize);
        println!("{width} by {height} read and saved in {took:?}");
        assert!(took < std::time::Duration::from_secs(1), "a paste should not be waited for: {took:?}");
    }
}
