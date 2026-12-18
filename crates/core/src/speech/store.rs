//! Speech models on this computer: downloading one, and removing it.
//!
//! The rules:
//!
//! * **Only when asked.** A model is downloaded when the user clicks *Download* on it, and at no other time.
//! * **Nothing unchecked is used.** What arrives goes to a file of its own (`<name>.part`) and gets the
//!   model's name only once it has the size and the SHA-256 the [catalog](super::catalog) gives it.
//! * **Nothing is downloaded twice.** One that was stopped goes on where it was.
//! * **The folder is the user's.** The app only ever touches the files of the models it knows there.

use std::fs;
use std::io::{self, Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use aws_lc_rs::digest;

use super::{DETECTOR, SPEECH_MODELS, SpeechModel};

/// How often a download tells how far it is.
const SAID: Duration = Duration::from_millis(100);
/// How often a download that broke off is taken up again by itself.
const TRIES: u32 = 5;
/// What is said of a download that was stopped by the user.
const STOPPED: &str = "Stopped.";

/// Why a download did not become a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// The user stopped it. It goes on from there the next time.
    Stopped,
    /// What went wrong, in words for the user.
    Failed(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Stopped => STOPPED,
            Self::Failed(why) => why,
        })
    }
}

impl std::error::Error for FetchError {}

fn failed(why: impl Into<String>) -> FetchError {
    FetchError::Failed(why.into())
}

/// Where `model` is in `folder`, if it is there whole.
#[must_use]
pub fn installed(folder: &Path, model: &SpeechModel) -> Option<PathBuf> {
    let file = folder.join(model.file);
    let there = fs::metadata(&file).is_ok_and(|about| about.is_file() && about.len() == model.size);
    there.then_some(file)
}

/// The models that are in `folder`, by id.
#[must_use]
pub fn all_installed(folder: &Path) -> Vec<&'static str> {
    SPEECH_MODELS.iter().filter(|model| installed(folder, model).is_some()).map(|model| model.id).collect()
}

/// How much of `model` was downloaded to `folder` before it was stopped, in bytes.
#[must_use]
pub fn begun(folder: &Path, model: &SpeechModel) -> u64 {
    fs::metadata(part(folder, model)).map_or(0, |about| about.len())
}

/// Removes `model` from `folder`, with what was downloaded of it.
///
/// # Errors
/// The file is there and cannot be removed.
pub fn remove(folder: &Path, model: &SpeechModel) -> io::Result<()> {
    for file in [folder.join(model.file), part(folder, model)] {
        match fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Takes the models of `from` along to `to`, another folder of the user's choice. One that is in both stays
/// in both. Says how many went.
///
/// # Errors
/// A folder cannot be made or a file cannot be moved. What went so far stays where it went.
pub fn take_along(from: &Path, to: &Path) -> io::Result<usize> {
    fs::create_dir_all(to)?;
    let mut moved = 0;
    for model in SPEECH_MODELS.iter().chain([&DETECTOR]) {
        let Some(file) = installed(from, model) else { continue };
        let there = to.join(model.file);
        if there.exists() {
            continue;
        }
        if fs::rename(&file, &there).is_err() {
            // Another disk: the copy gets the name once it is whole.
            let half = part(to, model);
            fs::copy(&file, &half)?;
            fs::rename(&half, &there)?;
            fs::remove_file(&file)?;
        }
        moved += 1;
    }
    Ok(moved)
}

fn part(folder: &Path, model: &SpeechModel) -> PathBuf {
    folder.join(format!("{}.part", model.file))
}

/// Downloads `model` to `folder`, with the small model that tells speech from silence if that is not there
/// yet. `said` is told how many bytes of the model are there, until it is done or `stop` is set.
///
/// # Errors
/// It was stopped, Hugging Face cannot be reached, the folder cannot be written to, or what arrived is not
/// the model. Nothing is left under the model's name.
pub fn fetch(
    folder: &Path,
    model: &SpeechModel,
    stop: &AtomicBool,
    said: &mut dyn FnMut(u64),
) -> Result<(), FetchError> {
    fs::create_dir_all(folder)
        .map_err(|e| failed(format!("The folder {} cannot be made: {}", folder.display(), because(&e))))?;
    for (wanted, shown) in [(&DETECTOR, false), (model, true)] {
        if installed(folder, wanted).is_none() {
            fetch_from(&wanted.url(), true, folder, wanted, stop, &mut |done| {
                if shown {
                    said(done);
                }
            })?;
        }
    }
    Ok(())
}

/// What went wrong with a file, in words.
fn because(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull => "the disk is full.".into(),
        io::ErrorKind::PermissionDenied => "you may not write there.".into(),
        _ => format!("{error}."),
    }
}

fn fetch_from(
    url: &str,
    secure: bool,
    folder: &Path,
    model: &SpeechModel,
    stop: &AtomicBool,
    said: &mut dyn FnMut(u64),
) -> Result<(), FetchError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .https_only(secure)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        // What does not arrive in this time is asked for again from where it was: a line that went dead is
        // left for a new one, and a slow one loses nothing.
        .timeout_recv_body(Some(Duration::from_secs(60)))
        .user_agent(concat!("atroxabot/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let path = part(folder, model);
    let save = |e: io::Error| failed(format!("{} could not be saved: {}", model.name, because(&e)));
    let mut file =
        fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path).map_err(save)?;
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buffer = vec![0; 256 * 1024];
    // What an earlier download left is read again: the checksum is of the whole file.
    let mut done = 0_u64;
    loop {
        let read = file.read(&mut buffer).map_err(save)?;
        if read == 0 {
            break;
        }
        if stop.load(Ordering::Relaxed) {
            return Err(FetchError::Stopped);
        }
        hash.update(&buffer[..read]);
        done += read as u64;
    }
    let again = |file: &mut fs::File, hash: &mut digest::Context, done: &mut u64| {
        *hash = digest::Context::new(&digest::SHA256);
        *done = 0;
        file.set_len(0).and_then(|()| file.rewind())
    };
    if done > model.size {
        again(&mut file, &mut hash, &mut done).map_err(save)?;
    }
    let mut tries = 0;
    while done < model.size {
        let before = done;
        let broke = match ask(&agent, url, done) {
            Ok((mut body, from)) => {
                if from != done {
                    again(&mut file, &mut hash, &mut done).map_err(save)?;
                }
                let mut last = Instant::now();
                said(done);
                loop {
                    if stop.load(Ordering::Relaxed) {
                        let _ = file.sync_all();
                        return Err(FetchError::Stopped);
                    }
                    let read = match body.read(&mut buffer) {
                        Ok(0) => break String::from("the connection was closed"),
                        Ok(read) => read,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => break e.to_string(),
                    };
                    // Longer than it is: not the model, and the checksum below says so.
                    let read = read.min(usize::try_from(model.size - done).unwrap_or(read));
                    hash.update(&buffer[..read]);
                    file.write_all(&buffer[..read]).map_err(save)?;
                    done += read as u64;
                    if done == model.size {
                        break String::new();
                    }
                    if last.elapsed() >= SAID {
                        last = Instant::now();
                        said(done);
                    }
                }
            }
            Err(Refused::Never(why)) => return Err(failed(why)),
            Err(Refused::Perhaps(why)) => why,
        };
        if done == model.size {
            break;
        }
        // It goes on by itself as long as something arrives now and then.
        tries = if done > before { 0 } else { tries + 1 };
        if tries >= TRIES {
            return Err(failed(format!("The download stopped: {broke}. It goes on from here when you try again.")));
        }
        pause(stop, Duration::from_secs(1 << tries.min(4)))?;
    }
    said(done);
    file.sync_all().map_err(save)?;
    drop(file);
    if hex(hash.finish().as_ref()) != model.sha256 {
        let _ = fs::remove_file(&path);
        return Err(failed(format!("What arrived is not {}, so it was removed. Try again.", model.name)));
    }
    fs::rename(&path, folder.join(model.file)).map_err(save)
}

/// Why a server did not send the file.
enum Refused {
    /// Asking again will not help.
    Never(String),
    /// It might.
    Perhaps(String),
}

/// Asks for the file from byte `from` on: what is sent, and the byte it begins at.
fn ask(agent: &ureq::Agent, url: &str, from: u64) -> Result<(impl io::Read + use<>, u64), Refused> {
    let mut request = agent.get(url);
    if from > 0 {
        request = request.header("Range", format!("bytes={from}-"));
    }
    let response = request.call().map_err(|e| Refused::Perhaps(format!("Hugging Face could not be reached ({e})")))?;
    let status = response.status().as_u16();
    let begins = response
        .headers()
        .get("Content-Range")
        .and_then(|range| range.to_str().ok()?.strip_prefix("bytes ")?.split('-').next()?.parse::<u64>().ok());
    match status {
        200 => Ok((response.into_body().into_reader(), 0)),
        206 if begins == Some(from) => Ok((response.into_body().into_reader(), from)),
        429 | 500..=599 => Err(Refused::Perhaps(format!("Hugging Face answered {status}"))),
        _ => Err(Refused::Never(format!("Hugging Face answered {status} for the model."))),
    }
}

/// Waits, unless it is stopped meanwhile.
fn pause(stop: &AtomicBool, length: Duration) -> Result<(), FetchError> {
    let until = Instant::now() + length;
    while Instant::now() < until {
        if stop.load(Ordering::Relaxed) {
            return Err(FetchError::Stopped);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    use super::*;

    /// A folder of the test's own, and a model that is `bytes`.
    fn small(name: &str, bytes: &[u8]) -> (PathBuf, SpeechModel) {
        let folder = std::env::temp_dir().join(format!("atroxabot-speech-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let sha256 = hex(digest::digest(&digest::SHA256, bytes).as_ref());
        let model = SpeechModel { size: bytes.len() as u64, sha256: sha256.leak(), file: "small.gguf", ..DETECTOR };
        (folder, model)
    }

    /// A server that sends `bytes`, closes after `most` bytes of an answer, and keeps what it was asked for.
    fn server(bytes: Vec<u8>, most: usize, ranges: bool) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&asked);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut range = String::new();
                for line in BufReader::new(&stream).lines() {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        value.clone_into(&mut range);
                    }
                }
                let from = range.trim_end_matches('-').parse::<usize>().ok().filter(|_| ranges);
                kept.lock().unwrap().push(range);
                let rest = &bytes[from.unwrap_or_default()..];
                let status = match from {
                    Some(from) => format!(
                        "206 Partial Content\r\nContent-Range: bytes {from}-{}/{}",
                        bytes.len() - 1,
                        bytes.len()
                    ),
                    None => "200 OK".into(),
                };
                let _ =
                    write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", rest.len());
                let _ = stream.write_all(&rest[..rest.len().min(most)]);
            }
        });
        (url, asked)
    }

    fn bytes(count: usize) -> Vec<u8> {
        (0..count).map(|at| (at * 31 % 251) as u8).collect()
    }

    #[test]
    fn a_download_that_breaks_off_goes_on_where_it_was() {
        let whole = bytes(700_000);
        let (folder, model) = small("resume", &whole);
        let (url, asked) = server(whole.clone(), 400_000, true);
        let mut said = Vec::new();
        fetch_from(&url, false, &folder, &model, &AtomicBool::new(false), &mut |done| said.push(done)).unwrap();
        assert_eq!(fs::read(folder.join(model.file)).unwrap(), whole);
        assert_eq!(begun(&folder, &model), 0, "nothing is left of the download");
        assert_eq!(installed(&folder, &model), Some(folder.join(model.file)));
        assert!(said.is_sorted() && said.last() == Some(&model.size));
        let asked = asked.lock().unwrap();
        assert!(asked.len() == 2 && asked[0].is_empty() && asked[1].starts_with('4'), "{asked:?}");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_server_that_cannot_go_on_sends_it_again() {
        let whole = bytes(50_000);
        let (folder, model) = small("again", &whole);
        fs::write(part(&folder, &model), &whole[..20_000]).unwrap();
        let (url, _) = server(whole.clone(), usize::MAX, false);
        fetch_from(&url, false, &folder, &model, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(fs::read(folder.join(model.file)).unwrap(), whole);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn what_is_not_the_model_never_gets_its_name() {
        let whole = bytes(50_000);
        let (folder, model) = small("other", &whole);
        let mut other = whole;
        other[40_000] ^= 1;
        let (url, _) = server(other, usize::MAX, true);
        let error = fetch_from(&url, false, &folder, &model, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(matches!(error, FetchError::Failed(why) if why.contains("is not")));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "nothing is kept of it");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn one_that_is_stopped_keeps_what_arrived() {
        let whole = bytes(2_000_000);
        let (folder, model) = small("stop", &whole);
        let (url, _) = server(whole, usize::MAX, true);
        let stop = AtomicBool::new(false);
        let ended = fetch_from(&url, false, &folder, &model, &stop, &mut |_| stop.store(true, Ordering::Relaxed));
        assert_eq!(ended, Err(FetchError::Stopped));
        assert!(installed(&folder, &model).is_none());
        assert!(part(&folder, &model).exists());
        remove(&folder, &model).unwrap();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        remove(&folder, &model).unwrap();
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn models_go_along_to_another_folder() {
        let (from, _) = small("from", &[]);
        let (to, _) = small("to", &[]);
        fs::write(from.join("something else.txt"), "mine").unwrap();
        let detector = fs::File::create(from.join(DETECTOR.file)).unwrap();
        detector.set_len(DETECTOR.size).unwrap();
        drop(detector);
        assert_eq!(take_along(&from, &to).unwrap(), 1);
        assert!(installed(&to, &DETECTOR).is_some() && installed(&from, &DETECTOR).is_none());
        assert!(from.join("something else.txt").exists(), "only models are touched");
        fs::remove_dir_all(from).unwrap();
        fs::remove_dir_all(to).unwrap();
    }

    /// Downloads a real model, the smallest.
    #[test]
    #[ignore = "live: downloads 135 MB from Hugging Face"]
    fn live_the_smallest_model_arrives() {
        let (folder, _) = small("live", &[]);
        let model = SpeechModel::by_id("parakeet-110m").unwrap();
        // Stopped once on the way, and taken up again.
        let stop = AtomicBool::new(false);
        let half = fetch(&folder, model, &stop, &mut |done| stop.store(done > model.size / 2, Ordering::Relaxed));
        assert_eq!(half, Err(FetchError::Stopped));
        assert!(begun(&folder, model) > model.size / 2);
        fetch(&folder, model, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(all_installed(&folder), ["parakeet-110m"]);
        assert!(installed(&folder, &DETECTOR).is_some());
        fs::remove_dir_all(folder).unwrap();
    }
}
