//! What is done to the sound before a model hears it: silence is told from speech, long pauses are
//! shortened, and a long recording is cut where it is quietest.

use std::ops::Range;

/// Samples a second, everywhere in this module: what every model hears.
pub(super) const RATE: usize = 16_000;
/// A pause is heard up to here; the rest of a longer one is left out. (Models drop the first word after a
/// long silence, and some write words into it.)
const PAUSE: usize = RATE * 5 / 2;
/// How much right before speech comes back is kept of a pause that was cut: the start of a word is quiet.
const BEFORE: usize = RATE * 3 / 10;
/// Speech shorter than this is a click or a cough.
const SHORTEST: usize = RATE * 16 / 100;
/// At least this sure that a frame is speech, it is.
const SPEECH: f32 = 0.4;
/// Below this, speech has ended.
const QUIET: f32 = 0.25;

/// Shortens the long pauses in what is recorded, frame by frame as it comes in, and knows whether anything
/// was said at all.
#[derive(Debug, Default)]
pub(super) struct Pauses {
    /// Samples since speech was last heard.
    quiet: usize,
    /// Samples of the speech going on.
    speaking: usize,
    /// The end of a pause that is being left out.
    held: Vec<f32>,
    /// Something was said.
    pub(super) heard: bool,
}

impl Pauses {
    /// Adds `frame`, which is speech with probability `speech`, to `clip`, unless a pause has gone on long enough.
    pub(super) fn add(&mut self, frame: &[f32], speech: f32, clip: &mut Vec<f32>) {
        let spoken = speech >= if self.speaking > 0 { QUIET } else { SPEECH };
        if spoken {
            clip.append(&mut self.held);
            clip.extend_from_slice(frame);
            self.quiet = 0;
            self.speaking += frame.len();
            self.heard |= self.speaking >= SHORTEST;
            return;
        }
        self.speaking = 0;
        self.quiet += frame.len();
        if self.quiet <= PAUSE {
            clip.extend_from_slice(frame);
        } else {
            self.held.extend_from_slice(frame);
            let extra = self.held.len().saturating_sub(BEFORE);
            self.held.drain(..extra);
        }
    }
}

/// Whether a recording is too quiet to hold speech, by its loudness alone. A model given silence writes
/// something anyway ("Thank you."), so it is not asked.
pub(super) fn silent(clip: &[f32]) -> bool {
    /// 30 ms.
    const WINDOW: usize = RATE * 3 / 100;
    // Loud enough for speech whatever the room: -50 dBFS.
    const LOUD: f32 = 0.003_162;
    // Below this nothing is speech: -66 dBFS.
    const FLOOR: f32 = 0.000_501;
    // 12 dB over what the room sounds like.
    const OVER: f32 = 4.0;
    let mut levels: Vec<f32> = clip.chunks(WINDOW).map(level).collect();
    if levels.iter().any(|level| *level >= LOUD) {
        return false;
    }
    let spoken = levels.clone();
    levels.sort_by(f32::total_cmp);
    let room = levels.get(levels.len() / 10).copied().unwrap_or_default();
    let least = (room * OVER).max(FLOOR);
    // 180 ms in a row.
    !spoken.windows(6).any(|run| run.iter().all(|level| *level >= least))
}

/// How loud `samples` are (RMS), without the constant offset some microphones add.
fn level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let count = samples.len() as f32;
    let mean = samples.iter().sum::<f32>() / count;
    (samples.iter().map(|sample| (sample - mean) * (sample - mean)).sum::<f32>() / count).sqrt()
}

/// Where a recording longer than `most` samples is cut: in the middle of the quietest tenth of a second of
/// the last five seconds before `most`, so no word is cut in two. `clip` holds at least `most`.
pub(super) fn cut(clip: &[f32], most: usize) -> usize {
    const SPAN: usize = RATE / 10;
    const STEP: usize = RATE / 100;
    let most = most.clamp(1, clip.len().max(1));
    let from = most.saturating_sub((RATE * 5).min(most / 2));
    let quietest = (from..most.saturating_sub(SPAN))
        .step_by(STEP)
        .filter_map(|at| Some((level(clip.get(at..at + SPAN)?), at)))
        .min_by(|a, b| a.0.total_cmp(&b.0));
    quietest.map_or(most, |(_, at)| at + SPAN / 2).max(1)
}

/// `clip` in parts of at most `most` samples, each cut where it is quietest.
pub(super) fn parts(clip: &[f32], most: usize) -> Vec<Range<usize>> {
    let (mut parts, mut start) = (Vec::new(), 0);
    while clip.len() - start > most {
        let end = start + cut(&clip[start..], most);
        parts.push(start..end);
        start = end;
    }
    if start < clip.len() {
        parts.push(start..clip.len());
    }
    parts
}

/// Adds `more` to `text`, a space between them where the script uses spaces.
pub(super) fn join(text: &mut String, more: &str) {
    let more = more.trim();
    let spaced =
        |c: char| !matches!(u32::from(c), 0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF);
    let trimmed = text.trim_end().len();
    text.truncate(trimmed);
    let between = text.chars().next_back().is_some_and(spaced) && more.chars().next().is_some_and(spaced);
    if between {
        text.push(' ');
    }
    text.push_str(more);
}

/// How much of `now` is what `before` said too, in bytes: up to the last whole word the two share.
pub(super) fn agreed(before: &str, now: &str) -> usize {
    let same = before.chars().zip(now.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    if same == now.len() {
        return same;
    }
    // Scripts without spaces agree letter by letter.
    let wide = now[..same].chars().next_back().is_some_and(|last| u32::from(last) >= 0x2E80);
    if wide { same } else { now[..same].rfind(char::is_whitespace).unwrap_or_default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_heard_the_same_twice_are_agreed_on() {
        let agreed = |before, now: &str| now[..agreed(before, now)].to_owned();
        assert_eq!(agreed("And so my", "And so my fellow"), "And so my".rsplit_once(' ').unwrap().0);
        assert_eq!(agreed("And so my fell", "And so my fellow Americans"), "And so my");
        assert_eq!(agreed("", "And"), "");
        assert_eq!(agreed("And so.", "And so."), "And so.");
        assert_eq!(agreed("Ça va être", "Ça va êtes"), "Ça va");
        assert_eq!(agreed("今日は天", "今日は良い"), "今日は");
    }

    /// A tone of `seconds` at `loudness`.
    fn tone(seconds: f32, loudness: f32) -> Vec<f32> {
        (0..(seconds * RATE as f32) as usize).map(|at| (at as f32 * 0.17).sin() * loudness).collect()
    }

    #[test]
    fn a_long_pause_is_shortened_and_the_start_of_the_next_word_stays() {
        let frame = [0.1f32; 512];
        let (mut pauses, mut clip) = (Pauses::default(), Vec::new());
        for _ in 0..20 {
            pauses.add(&frame, 0.9, &mut clip);
        }
        assert!(pauses.heard);
        let spoken = clip.len();
        // Ten seconds of nothing.
        for _ in 0..(10 * RATE / 512) {
            pauses.add(&[0.0; 512], 0.01, &mut clip);
        }
        assert!(clip.len() <= spoken + PAUSE, "the rest of the pause is left out");
        let before = clip.len();
        pauses.add(&frame, 0.9, &mut clip);
        assert_eq!(clip.len(), before + BEFORE + 512, "with what came right before the speech");
    }

    #[test]
    fn a_click_is_not_speech() {
        let (mut pauses, mut clip) = (Pauses::default(), Vec::new());
        for speech in [0.0, 0.9, 0.9, 0.0, 0.0, 0.8, 0.0] {
            pauses.add(&[0.1; 512], speech, &mut clip);
        }
        assert!(!pauses.heard);
        assert_eq!(clip.len(), 7 * 512, "and nothing of a short pause is left out");
    }

    #[test]
    fn a_quiet_room_is_silence_and_a_quiet_voice_is_not() {
        assert!(silent(&[]));
        assert!(silent(&vec![0.0; RATE]));
        assert!(silent(&vec![0.2; RATE]), "a constant offset is no sound");
        assert!(silent(&tone(2.0, 0.0004)), "a steady hum is the room");
        let mut whisper = tone(1.0, 0.0002);
        whisper.extend(tone(0.4, 0.003));
        whisper.extend(tone(1.0, 0.0002));
        assert!(!silent(&whisper), "a whisper over a silent room");
        assert!(!silent(&tone(0.1, 0.1)));
    }

    #[test]
    fn a_long_recording_is_cut_in_its_pauses_and_nothing_is_lost() {
        let mut clip = tone(27.0, 0.2);
        clip.extend(vec![0.0; RATE / 2]);
        clip.extend(tone(20.0, 0.2));
        let cuts = parts(&clip, 30 * RATE);
        assert_eq!(cuts.len(), 2);
        assert!((27 * RATE..27 * RATE + RATE / 2).contains(&cuts[0].end), "in the pause: {}", cuts[0].end);
        assert_eq!((cuts[0].start, cuts[1].start, cuts[1].end), (0, cuts[0].end, clip.len()));
        assert!(parts(&[], 100).is_empty());
        // Never an endless loop, however small a part may be.
        assert_eq!(parts(&clip[..50], 1).len(), 50);
    }

    #[test]
    fn parts_are_joined_as_their_script_does() {
        let mut text = String::from("One.");
        join(&mut text, " Two. ");
        assert_eq!(text, "One. Two.");
        let mut text = String::from("你好。");
        join(&mut text, "再见。");
        assert_eq!(text, "你好。再见。");
        let mut text = String::new();
        join(&mut text, " First");
        assert_eq!(text, "First");
    }
}
