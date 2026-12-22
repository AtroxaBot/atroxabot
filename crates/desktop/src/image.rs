//! Image thumbnails: decoding on worker threads and the RGBA image atlas.
//!
//! [`Painter::image`](crate::paint::Painter::image) asks the [`ImageAtlas`]
//! for a thumbnail of a file at an exact pixel size. A miss is queued; the
//! app decodes it on a worker ([`thumbnail`]) and hands the pixels back with
//! [`ImageAtlas::insert`]. Decoded pixels are not kept on the CPU: an image
//! evicted from the atlas is decoded again when it scrolls back into view,
//! so memory stays bounded by the atlas.
//!
//! A picture opened to be looked at is a thumbnail too, a large one: the
//! whole image, as large as fits a box ([`ImageKey::whole`]).
//!
//! Looked at from nearer, it is drawn from its own pixels: they are in a
//! texture of their own ([`ImageAtlas::opened`]) for as long as it is drawn.
//!
//! PNG, JPEG and WebP are decoded (by `atroxabot_core::picture`): the
//! formats portraits are accepted in.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;

pub use atroxabot_core::picture::Pixels;
use atroxabot_core::picture::{cover, decode, fit, orient};

use crate::atlas::Shelves;
use crate::text::{ATLAS_SIZE, Upload, pad};

/// Largest file read for a thumbnail.
const MAX_FILE: u64 = 32 << 20;
/// Largest thumbnail side, in pixels.
pub const MAX_THUMB: u32 = 1024;
/// Largest whole picture, in pixels: as wide as the atlas takes, and short
/// enough to leave the thumbnails under it their room.
pub const MAX_WHOLE: (u32, u32) = (ATLAS_SIZE - 1, 1536);

/// Longest side of an opened picture's own texture, and the most pixels it
/// has: a larger one is a little smaller there.
const MAX_OPENED: (u32, usize) = (8192, 24_000_000);
/// How many smaller copies an opened picture gets, each half the one before:
/// between as large as fits and its own size it is drawn from those.
const SMALLER: u32 = 3;

/// A thumbnail: the file and the exact size it is drawn at.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageKey {
    /// Absolute path of the image file.
    pub path: String,
    /// Width in physical pixels.
    pub w: u32,
    /// Height in physical pixels.
    pub h: u32,
    /// The whole image, as large as fits `w`×`h` and no larger than it is,
    /// instead of one that covers `w`×`h` and is cropped to it.
    pub whole: bool,
}

impl ImageKey {
    /// The key of the picture at `path` at its own size, for a texture of its own.
    fn opened(path: &str, side: u32) -> Self {
        Self { path: path.to_owned(), w: side, h: side, whole: true }
    }

    /// Whether it is one of those: larger than anything the atlas takes.
    fn is_opened(&self) -> bool {
        self.whole && self.h > MAX_WHOLE.1
    }
}

/// What [`ImageAtlas::lookup`] found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lookup {
    /// In the atlas at this texel rectangle.
    Ready([f32; 4]),
    /// Being decoded (or queued).
    Loading,
    /// The file is not a readable image.
    Failed,
}

/// CPU side of the image atlas.
pub struct ImageAtlas {
    entries: HashMap<ImageKey, ([f32; 4], u16)>,
    shelves: Shelves,
    /// Decodes in flight, and misses not yet handed to [`ImageAtlas::take_wanted`].
    pending: HashSet<ImageKey>,
    wanted: Vec<ImageKey>,
    /// Files that did not decode; not retried.
    failed: HashSet<String>,
    /// Thumbnails not yet copied to the GPU texture.
    pub uploads: Vec<Upload>,
    /// The picture that is open.
    opened: Option<Opened>,
    /// The longest side the GPU takes a texture of.
    most_side: u32,
}

/// The picture that is open, drawn from its own pixels.
struct Opened {
    path: String,
    /// Its size, once its pixels are there.
    size: Option<(u32, u32)>,
    /// It was asked for in this frame.
    drawn: bool,
}

impl Default for ImageAtlas {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            shelves: Shelves::new(ATLAS_SIZE),
            pending: HashSet::new(),
            wanted: Vec::new(),
            failed: HashSet::new(),
            uploads: Vec::new(),
            opened: None,
            most_side: MAX_OPENED.0,
        }
    }
}

impl ImageAtlas {
    /// An empty one for a GPU that takes textures of at most `most_side` texels a side.
    #[must_use]
    pub fn new(most_side: u32) -> Self {
        Self { most_side, ..Self::default() }
    }

    /// Starts a frame, for least-recently-used eviction.
    pub fn next_frame(&mut self) {
        self.shelves.next_frame();
    }

    /// A frame of the window is drawn: a picture that was open and is not in it is closed.
    pub fn close_unused(&mut self) {
        // Its texture is given back for the smallest there is.
        if self.opened.as_mut().is_some_and(|open| !std::mem::take(&mut open.drawn))
            && let Some(Opened { path, size, .. }) = self.opened.take()
        {
            self.pending.retain(|key| !(key.is_opened() && key.path == path));
            if size.is_some() {
                self.uploads.retain(|upload| !upload.alone);
                self.uploads.push(Upload { x: 0, y: 0, w: 1, h: 1, data: vec![0; 4], alone: true });
            }
        }
    }

    /// The size of the picture at `path` in the texture of its own that an opened one has, once it is there.
    /// Asked for in every frame it is open: the first that does not ask closes it
    /// ([`ImageAtlas::close_unused`]).
    pub fn opened(&mut self, path: &str) -> Option<(u32, u32)> {
        if self.opened.as_ref().is_none_or(|open| open.path != path) {
            self.opened = Some(Opened { path: path.to_owned(), size: None, drawn: true });
        }
        let Opened { size, drawn, .. } = self.opened.as_mut()?;
        *drawn = true;
        if size.is_none() && !self.failed.contains(path) {
            let key = ImageKey::opened(path, self.most_side.min(MAX_OPENED.0));
            if key.is_opened() && self.pending.insert(key.clone()) {
                self.wanted.push(key);
            }
        }
        *size
    }

    /// Finds a thumbnail for drawing this frame, queueing a decode on a miss.
    pub fn lookup(&mut self, key: &ImageKey) -> Lookup {
        if let Some(&(uv, shelf)) = self.entries.get(key) {
            self.shelves.touch(shelf);
            return Lookup::Ready(uv);
        }
        if self.failed.contains(&key.path) {
            return Lookup::Failed;
        }
        let most = if key.whole { MAX_WHOLE } else { (MAX_THUMB, MAX_THUMB) };
        if key.w == 0 || key.h == 0 || key.w > most.0 || key.h > most.1 {
            return Lookup::Failed;
        }
        if self.pending.insert(key.clone()) {
            self.wanted.push(key.clone());
        }
        Lookup::Loading
    }

    /// A thumbnail of the file of `key` at another size but the same
    /// proportions, to stand in while `key` is decoded: a picture being
    /// resized keeps showing.
    pub fn stand_in(&mut self, key: &ImageKey) -> Option<[f32; 4]> {
        let ratio = |w: u32, h: u32| f64::from(w) / f64::from(h.max(1));
        let wanted = ratio(key.w, key.h);
        let (_, &(uv, row)) = self.entries.iter().find(|(other, _)| {
            other.path == key.path && other.whole == key.whole && (ratio(other.w, other.h) / wanted - 1.0).abs() < 0.02
        })?;
        self.shelves.touch(row);
        Some(uv)
    }

    /// The thumbnail `key` of a picture the app carries itself (`bytes`, a
    /// platform's mark), decoded here and now when it is not in the atlas:
    /// it is small, and a mark must not appear a frame after its row.
    /// `None` when it cannot be decoded or the atlas has no room this frame.
    pub fn carried(&mut self, key: &ImageKey, bytes: &[u8]) -> Option<[f32; 4]> {
        if !self.entries.contains_key(key) && !self.failed.contains(&key.path) {
            self.insert(key.clone(), scaled(bytes, key));
        }
        let &(uv, row) = self.entries.get(key)?;
        self.shelves.touch(row);
        Some(uv)
    }

    /// Thumbnails to decode, each handed out once.
    pub fn take_wanted(&mut self) -> Vec<ImageKey> {
        std::mem::take(&mut self.wanted)
    }

    /// Stores a decoded thumbnail (`key.w`×`key.h`, or for a whole picture
    /// whatever of that it fills), or remembers that the file could not be
    /// decoded.
    pub fn insert(&mut self, key: ImageKey, pixels: Result<Pixels, String>) {
        self.pending.remove(&key);
        if key.is_opened() {
            // One that was closed meanwhile is nobody's.
            if let Some(open) = self.opened.as_mut().filter(|open| open.path == key.path) {
                match pixels {
                    Ok((data, w, h)) => {
                        open.size = Some((w, h));
                        self.uploads.retain(|upload| !upload.alone);
                        self.uploads.push(Upload { x: 0, y: 0, w, h, data, alone: true });
                    }
                    Err(e) => {
                        crate::log::error(format!("cannot show {} at its own size: {e}", key.path));
                        self.failed.insert(key.path);
                    }
                }
            }
            return;
        }
        let (pixels, w, h) = match pixels {
            Ok((pixels, w, h)) => {
                let sized = if key.whole { w <= key.w && h <= key.h } else { (w, h) == (key.w, key.h) };
                if !sized || w == 0 || h == 0 || pixels.len() != w as usize * h as usize * 4 {
                    return;
                }
                (pixels, w, h)
            }
            Err(e) => {
                crate::log::error(format!("no thumbnail for {}: {e}", key.path));
                self.failed.insert(key.path);
                return;
            }
        };
        let slot = match self.shelves.alloc(w + 1, h + 1) {
            Some(slot) => slot,
            // No shelf tall enough for a whole picture is free: the atlas starts over, and
            // what else is on screen is decoded again as it is drawn.
            None if key.whole => {
                self.shelves = Shelves::new(ATLAS_SIZE);
                self.entries.clear();
                let Some(slot) = self.shelves.alloc(w + 1, h + 1) else { return };
                slot
            }
            // Everything on screen is in use; it is decoded again when drawn.
            None => return,
        };
        if let Some(shelf) = slot.evicted {
            self.entries.retain(|_, (_, s)| *s != shelf);
        }
        self.uploads.push(Upload {
            x: slot.x,
            y: slot.y,
            w: w + 1,
            h: h + 1,
            data: pad(&pixels, w, h, 4),
            alone: false,
        });
        let uv = [slot.x as f32, slot.y as f32, w as f32, h as f32];
        self.entries.insert(key, (uv, slot.shelf));
    }
}

/// Decodes the image at `key.path` and scales it to cover `key.w`×`key.h`,
/// cropping the overflow evenly; or, for a whole picture, to fit inside
/// that, never larger than it is. An opened one has its smaller copies
/// behind it. Slow: run it on a worker thread.
///
/// # Errors
/// A human-readable reason: unreadable, too large, or not a PNG, JPEG or
/// WebP.
pub fn thumbnail(key: &ImageKey) -> Result<Pixels, String> {
    let mut bytes = Vec::new();
    fs::File::open(&key.path).and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_FILE {
        return Err("the file is too large".into());
    }
    scaled(&bytes, key)
}

/// Decodes the image in `bytes` and scales it as `key` asks ([`thumbnail`]).
///
/// # Errors
/// A human-readable reason: not a PNG, JPEG or WebP.
pub fn scaled(bytes: &[u8], key: &ImageKey) -> Result<Pixels, String> {
    let (rgba, w, h, orientation) = decode(bytes)?;
    // Orientations 5–8 swap the axes: scale for the transposed size.
    let swap = orientation >= 5;
    let (tw, th) = if swap { (key.h, key.w) } else { (key.w, key.h) };
    let (tw, th) = if key.is_opened() {
        // As it is, unless it is too much for that.
        let most = MAX_OPENED.1 as f64 / (f64::from(w) * f64::from(h)).max(1.0);
        let side = |length: u32| ((f64::from(length) * most.sqrt().min(1.0)) as u32).clamp(1, tw);
        fit((w, h), (side(w), side(h)))
    } else if key.whole {
        fit((w, h), (tw, th))
    } else {
        (tw, th)
    };
    let small = if (tw, th) == (w, h) { rgba } else { cover(&rgba, w, h, tw, th) };
    let mut upright = if (2..=8).contains(&orientation) { orient(&small, tw, th, orientation) } else { small };
    let (tw, th) = if swap { (th, tw) } else { (tw, th) };
    if key.is_opened() {
        let (mut from, mut size) = (0, (tw, th));
        for _ in 1..levels(tw, th) {
            let half = ((size.0 / 2).max(1), (size.1 / 2).max(1));
            let smaller = cover(&upright[from..], size.0, size.1, half.0, half.1);
            from = upright.len();
            upright.extend_from_slice(&smaller);
            size = half;
        }
    }
    Ok((upright, tw, th))
}

/// How many sizes of an opened picture of `w` by `h` there are, with its own.
#[must_use]
pub fn levels(w: u32, h: u32) -> u32 {
    (w.max(h).max(1).ilog2() + 1).min(SMALLER + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(pixels).unwrap();
        out
    }

    #[test]
    fn a_mark_the_app_carries_is_there_at_once() {
        let picture = crate::logo::Picture::Antigravity;
        let key = ImageKey { path: picture.key().into(), w: 32, h: 32, whole: false };
        // In its own colours, on a clear ground: the corners are empty, the arch is not.
        let (pixels, w, h) = scaled(picture.bytes(), &key).expect("it decodes");
        assert_eq!((w, h, pixels.len()), (32, 32, 32 * 32 * 4));
        let alpha = |x: usize, y: usize| pixels[(y * 32 + x) * 4 + 3];
        assert_eq!((alpha(0, 0), alpha(31, 0)), (0, 0));
        assert!(alpha(16, 6) > 200 && alpha(2, 29) > 0, "the top of the arch and a foot");
        let mut atlas = ImageAtlas::default();
        let uv = atlas.carried(&key, picture.bytes()).expect("no frame's wait");
        assert_eq!(&uv[2..], [32.0, 32.0]);
        assert!(atlas.take_wanted().is_empty(), "no worker is asked");
        assert_eq!((atlas.carried(&key, picture.bytes()), atlas.uploads.len()), (Some(uv), 1), "decoded once");
        // What is no picture is said once, and not decoded at every frame.
        let broken = ImageKey { path: "logo:broken".into(), ..key };
        assert_eq!((atlas.carried(&broken, b"no png"), atlas.carried(&broken, b"no png")), (None, None));
    }

    #[test]
    fn a_size_being_decoded_has_another_stand_in() {
        let mut atlas = ImageAtlas::default();
        let key = |path: &str, w, h| ImageKey { path: path.into(), w, h, whole: false };
        atlas.insert(key("a.png", 40, 20), Ok((vec![0; 40 * 20 * 4], 40, 20)));
        assert_eq!(atlas.lookup(&key("a.png", 60, 30)), Lookup::Loading);
        assert!(atlas.stand_in(&key("a.png", 60, 30)).is_some(), "the same proportions");
        assert!(atlas.stand_in(&key("a.png", 30, 30)).is_none(), "other proportions would stretch it");
        assert!(atlas.stand_in(&key("b.png", 60, 30)).is_none(), "another file");
        assert!(atlas.stand_in(&ImageKey { whole: true, ..key("a.png", 60, 30) }).is_none());
    }

    #[test]
    fn decodes_crops_and_rejects() {
        let dir = std::env::temp_dir().join(format!("atroxabot-thumb-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // 4×2: left half red, right half blue.
        let red_blue: Vec<u8> = (0..8).flat_map(|i| if i % 4 < 2 { [255, 0, 0] } else { [0, 0, 255] }).collect();
        let path = dir.join("a.png");
        fs::write(&path, png(4, 2, &red_blue)).unwrap();
        let key = |w, h| ImageKey { path: path.to_string_lossy().into_owned(), w, h, whole: false };

        // Covering 2×2 keeps the middle: half red, half blue.
        let (square, ..) = thumbnail(&key(2, 2)).unwrap();
        assert_eq!(&square[..4], [255, 0, 0, 255]);
        assert_eq!(&square[4..8], [0, 0, 255, 255]);
        // Upscaling repeats pixels.
        assert_eq!(thumbnail(&key(8, 4)).unwrap().0.len(), 8 * 4 * 4);
        // The whole picture is all of it: as it is where there is room, smaller where there is not.
        let whole = |w, h| thumbnail(&ImageKey { whole: true, ..key(w, h) }).unwrap();
        let (all, w, h) = whole(100, 100);
        assert_eq!((w, h, &all[..4], &all[12..16]), (4, 2, &[255, 0, 0, 255][..], &[0, 0, 255, 255][..]));
        let (half, w, h) = whole(2, 100);
        assert_eq!((w, h, &half[..]), (2, 1, &[255, 0, 0, 255, 0, 0, 255, 255][..]));

        fs::write(&path, b"\x89PNG\r\n\x1a\ngarbage").unwrap();
        assert!(thumbnail(&key(2, 2)).is_err());
        fs::write(&path, [0xFF, 0xD8, 0xFF, 0x00, 0x01]).unwrap();
        assert!(thumbnail(&key(2, 2)).is_err());
        fs::write(&path, b"GIF89a").unwrap();
        assert!(thumbnail(&key(2, 2)).is_err());
        fs::write(&path, b"RIFF\0\0\0\0WEBPgarbage").unwrap();
        assert!(thumbnail(&key(2, 2)).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn atlas_queues_each_miss_once() {
        let mut atlas = ImageAtlas::default();
        let key = ImageKey { path: "x".into(), w: 2, h: 2, whole: false };
        assert_eq!(atlas.lookup(&key), Lookup::Loading);
        assert_eq!(atlas.lookup(&key), Lookup::Loading);
        assert_eq!(atlas.take_wanted(), std::slice::from_ref(&key));
        assert!(atlas.take_wanted().is_empty());
        atlas.insert(key.clone(), Ok((vec![0; 16], 2, 2)));
        assert!(matches!(atlas.lookup(&key), Lookup::Ready(_)));
        assert_eq!(atlas.uploads.len(), 1);
        let broken = ImageKey { path: "y".into(), w: 2, h: 2, whole: false };
        atlas.insert(broken.clone(), Err("bad".into()));
        assert_eq!(atlas.lookup(&broken), Lookup::Failed);
    }

    #[test]
    fn an_opened_picture_has_its_own_pixels_for_as_long_as_it_is_drawn() {
        // Four by two, red and blue halves: as it is, then each smaller copy half the one before.
        let red_blue: Vec<u8> = (0..8).flat_map(|i| if i % 4 < 2 { [255, 0, 0] } else { [0, 0, 255] }).collect();
        let key = ImageKey::opened("a.png", 8192);
        let (data, w, h) = scaled(&png(4, 2, &red_blue), &key).unwrap();
        assert_eq!((w, h, levels(w, h)), (4, 2, 3));
        assert_eq!(data.len(), (4 * 2 + 2 + 1) * 4);
        assert_eq!(&data[32..40], [255, 0, 0, 255, 0, 0, 255, 255]);
        // One that is too much for a texture is a little smaller, its proportions kept.
        assert_eq!((levels(1, 1), levels(3000, 10)), (1, SMALLER + 1));

        let mut atlas = ImageAtlas::default();
        assert_eq!((atlas.opened("a.png"), atlas.opened("a.png")), (None, None));
        assert_eq!(atlas.take_wanted(), std::slice::from_ref(&key), "asked for once");
        atlas.insert(key.clone(), Ok((data.clone(), w, h)));
        assert_eq!(atlas.opened("a.png"), Some((4, 2)));
        assert!(atlas.uploads.len() == 1 && atlas.uploads[0].alone && atlas.entries.is_empty());
        // Drawn in every frame it stays; the first without it gives its texture back.
        atlas.close_unused();
        atlas.opened("a.png");
        atlas.close_unused();
        assert!(atlas.opened.is_some());
        atlas.close_unused();
        assert!(atlas.opened.is_none());
        assert_eq!(atlas.uploads.iter().map(|it| (it.alone, it.w, it.h)).collect::<Vec<_>>(), [(true, 1, 1)]);
        // Pixels that come after it was closed are nobody's, and it is read again when it opens again.
        atlas.uploads.clear();
        atlas.insert(key.clone(), Ok((data, w, h)));
        assert!(atlas.uploads.is_empty());
        assert_eq!((atlas.opened("a.png"), atlas.take_wanted().len()), (None, 1));
        // What cannot be read is not asked for again.
        atlas.insert(key, Err("bad".into()));
        assert_eq!((atlas.opened("a.png"), atlas.take_wanted().len()), (None, 0));
    }

    #[test]
    fn a_whole_picture_is_stored_at_the_size_it_came_out() {
        let mut atlas = ImageAtlas::default();
        let key = ImageKey { path: "x".into(), w: 1000, h: 800, whole: true };
        assert_eq!(atlas.lookup(&key), Lookup::Loading);
        // Pixels that are not the size they say, or larger than was asked for, are dropped.
        atlas.insert(key.clone(), Ok((vec![0; 16], 3, 2)));
        atlas.insert(key.clone(), Ok((vec![0; 1001 * 4], 1001, 1)));
        assert_eq!(atlas.lookup(&key), Lookup::Loading);
        atlas.insert(key.clone(), Ok((vec![0; 300 * 200 * 4], 300, 200)));
        assert!(matches!(atlas.lookup(&key), Lookup::Ready([_, _, 300.0, 200.0])));
        // One that is larger than the atlas takes is not asked for at all.
        let huge = ImageKey { w: MAX_WHOLE.0 + 1, ..key.clone() };
        assert_eq!(atlas.lookup(&huge), Lookup::Failed);
        assert_eq!(atlas.lookup(&ImageKey { whole: false, ..key }), Lookup::Loading, "a thumbnail of its own");

        // With the atlas full of thumbnails in use, a whole picture has it started over.
        let mut full = ImageAtlas::default();
        let thumb = |index: u32| ImageKey { path: index.to_string(), w: 1023, h: 1023, whole: false };
        for index in 0..4 {
            full.insert(thumb(index), Ok((vec![0; 1023 * 1023 * 4], 1023, 1023)));
        }
        assert!(matches!(full.lookup(&thumb(0)), Lookup::Ready(_)));
        let tall = ImageKey { path: "tall".into(), w: 1200, h: 1500, whole: true };
        full.insert(tall.clone(), Ok((vec![0; 1200 * 1500 * 4], 1200, 1500)));
        assert!(matches!(full.lookup(&tall), Lookup::Ready(_)));
        assert_eq!(full.lookup(&thumb(0)), Lookup::Loading, "and the thumbnails are decoded again");
    }
}
