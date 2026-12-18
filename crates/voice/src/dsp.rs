//! Loudness and sample-rate conversion.

/// Root mean square of the samples, on the `i16` scale (0 to 32768).
pub(crate) fn rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&sample| f64::from(sample) * f64::from(sample)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// Streaming resampler for mono audio; chunk boundaries do not show in the output.
///
/// Each output sample is a weighted sum of the input around it (a windowed sinc). What the lower of the two
/// rates cannot hold is filtered out: let through, the hiss of an "s" recorded at 48 kHz folds down into the
/// voice at 16 kHz, and a speech model hears other words.
pub(crate) struct Resampler {
    /// The output is `up / down` times the input's rate, in lowest terms.
    up: usize,
    down: usize,
    /// How many input samples on each side count.
    half: usize,
    /// The weights, `2 * half` for each of the [`PHASES`] places an output sample can have between two input samples.
    weights: Vec<f32>,
    phases: usize,
    /// The input still needed. Starts with `half` samples of silence.
    input: Vec<f32>,
    /// The input sample the next output sample lies at or after, as an index of `input`.
    at: usize,
    /// How far beyond it, in `1 / up`.
    beyond: usize,
}

/// The most places between two input samples that are told apart; the usual pairs of rates have fewer.
const PHASES: usize = 1024;
/// How many zero crossings of the sinc count on each side.
const CROSSINGS: f64 = 16.0;

impl Resampler {
    pub(crate) fn new(from: u32, to: u32) -> Self {
        let (from, to) = (from.max(1) as usize, to.max(1) as usize);
        let common = greatest_common_divisor(from, to);
        let (up, down) = (to / common, from / common);
        // The part of the input's band that the output can hold, less a little for the filter's slope.
        let band = if down > up { 0.94 * up as f64 / down as f64 } else { 1.0 };
        let half = (CROSSINGS / band).ceil() as usize;
        let phases = up.min(PHASES);
        let mut weights = Vec::with_capacity(phases * half * 2);
        for phase in 0..phases {
            let beyond = phase as f64 / phases as f64;
            let row: Vec<f64> = (0..2 * half)
                .map(|index| {
                    // How far this input sample lies from the output sample.
                    let distance = index as f64 - (half - 1) as f64 - beyond;
                    let x = std::f64::consts::PI * distance * band;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                    // Blackman's window over the samples that count.
                    let along = (distance / half as f64).clamp(-1.0, 1.0) * std::f64::consts::PI;
                    sinc * (0.42 + 0.5 * along.cos() + 0.08 * (2.0 * along).cos())
                })
                .collect();
            // Each adds up to one, so a constant stays itself.
            let sum: f64 = row.iter().sum();
            weights.extend(row.iter().map(|weight| (weight / sum) as f32));
        }
        Self { up, down, half, weights, phases, input: vec![0.0; half], at: half, beyond: 0 }
    }

    /// Appends the resampled `input` to `output`. Its last millisecond or so comes with the next chunk, which
    /// says what follows it.
    pub(crate) fn process(&mut self, input: &[i16], output: &mut Vec<i16>) {
        if self.up == self.down {
            output.extend_from_slice(input);
            return;
        }
        self.input.extend(input.iter().map(|&sample| f32::from(sample)));
        while let Some(around) = self.input.get(self.at + 1 - self.half..=self.at + self.half) {
            let phase = self.beyond * self.phases / self.up;
            let row = &self.weights[phase * 2 * self.half..][..2 * self.half];
            let sum: f32 = around.iter().zip(row).map(|(sample, weight)| sample * weight).sum();
            output.push(sum.round() as i16);
            self.beyond += self.down;
            self.at += self.beyond / self.up;
            self.beyond %= self.up;
        }
        // What no output sample to come looks at goes.
        let done = (self.at + 1).saturating_sub(self.half).min(self.input.len());
        self.input.drain(..done);
        self.at -= done;
    }
}

fn greatest_common_divisor(a: usize, b: usize) -> usize {
    if b == 0 { a } else { greatest_common_divisor(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resample(from: u32, to: u32, chunks: &[&[i16]]) -> Vec<i16> {
        let mut resampler = Resampler::new(from, to);
        let mut output = Vec::new();
        for chunk in chunks {
            resampler.process(chunk, &mut output);
        }
        output
    }

    #[test]
    fn rms_of_silence_a_constant_and_nothing() {
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(rms(&[0; 480]), 0.0);
        assert!((rms(&[1000; 480]) - 1000.0).abs() < 0.01);
        assert!((rms(&[3, -4, 3, -4]) - 3.535).abs() < 0.01);
    }

    #[test]
    fn same_rate_passes_through() {
        assert_eq!(resample(16_000, 16_000, &[&[1, 2, 3], &[4]]), [1, 2, 3, 4]);
    }

    /// A tone of `hertz` at `rate`, a second of it.
    fn tone(hertz: f64, rate: u32) -> Vec<i16> {
        let step = hertz * std::f64::consts::TAU / f64::from(rate);
        (0..rate).map(|at| ((f64::from(at) * step).sin() * 10_000.0) as i16).collect()
    }

    /// The pairs of rates the app converts between.
    const RATES: [(u32, u32); 6] =
        [(48_000, 16_000), (44_100, 16_000), (8_000, 16_000), (24_000, 48_000), (24_000, 44_100), (96_000, 16_000)];

    #[test]
    fn a_voice_comes_through_as_it_was_and_in_time() {
        for (from, to) in RATES {
            let output = resample(from, to, &[&tone(440.0, from)]);
            assert!(output.len().abs_diff(to as usize) < to as usize / 250, "{from} -> {to}: {}", output.len());
            let wanted = tone(440.0, to);
            // But for the first moments, where the filter starts from silence.
            let pairs = output.iter().zip(&wanted).skip(to as usize / 100);
            let worst = pairs.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst < 120, "{from} -> {to}: off by {worst}");
        }
    }

    #[test]
    fn what_the_lower_rate_cannot_hold_is_filtered_out() {
        // 11 kHz would come back as 5 kHz at 16,000 samples a second.
        for from in [48_000, 44_100, 96_000] {
            let output = resample(from, 16_000, &[&tone(11_000.0, from)]);
            assert!(rms(&output[200..]) < 30.0, "{from}: {}", rms(&output[200..]));
        }
    }

    #[test]
    fn a_constant_stays_itself() {
        for (from, to) in RATES {
            let output = resample(from, to, &[&vec![1000; from as usize / 10]]);
            assert!(output.iter().skip(to as usize / 100).all(|sample| sample.abs_diff(1000) <= 1), "{from} -> {to}");
        }
    }

    #[test]
    fn chunking_does_not_change_the_output() {
        let wave: Vec<i16> = (0..2000).map(|i| ((f64::from(i) * 0.05).sin() * 10_000.0) as i16).collect();
        for (from, to) in [(48_000, 16_000), (44_100, 16_000), (24_000, 48_000), (24_000, 44_100)] {
            let whole = resample(from, to, &[&wave]);
            let split = resample(from, to, &[&wave[..7], &wave[7..8], &wave[8..1001], &[], &wave[1001..]]);
            assert_eq!(whole, split, "{from} -> {to}");
        }
    }
}
