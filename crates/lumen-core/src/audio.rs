//! Sound analysis for audio-reactive effects.
//!
//! The core does no audio capture. Whoever captures sound (a Windows loopback stream, a demo
//! generator, a test) pushes mono samples into an [`Analyzer`], which turns them into [`Levels`]:
//! how loud it is, how much bass, mid and treble, 16 bands of a spectrum, and a pulse on each beat.
//! The levels are published to an [`AudioFeed`], which the audio effects read once per frame.
//!
//! Everything is relative: an automatic gain follows the loudest recent sound, so a quiet song and a
//! loud one move the lights about equally, while silence stays dark (the gain never drops below a
//! floor, so room noise is not blown up into movement).

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Bands of the spectrum, from low to high, spaced evenly in pitch.
pub const BANDS: usize = 16;
/// Samples per analysis window. At 48 kHz that is 43 ms.
pub const FFT_SIZE: usize = 2048;
/// New samples between two analyses. At 48 kHz about 94 analyses a second.
pub const HOP: usize = 512;

const LOWEST_HZ: f32 = 40.0;
const HIGHEST_HZ: f32 = 16_000.0;
/// Quieter than this (a spectrum amplitude) counts as silence however the gain is set.
const SPECTRUM_FLOOR: f32 = 0.004;
/// The same for the overall loudness (RMS).
const LEVEL_FLOOR: f32 = 0.004;
/// How much of the gain reference is kept after one analysis (it falls slowly after a loud passage).
const GAIN_FALL: f32 = 0.9985;
/// A beat needs the bass to jump this far over its recent average ...
const BEAT_RATIO: f32 = 1.35;
const BEAT_MARGIN: f32 = 0.08;
/// ... and to be at least this strong, and at least this many analyses (about 85 ms) after the last one.
const BEAT_MIN_BASS: f32 = 0.25;
const BEAT_COOLDOWN: u32 = 8;
const BEAT_FALL: f32 = 0.88;

/// What the sound is doing right now. Every number is 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Levels {
    /// How loud it is overall.
    pub level: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    /// 1 on a beat, then falling back towards 0.
    pub beat: f32,
    /// The spectrum from low to high.
    pub bands: [f32; BANDS],
}

/// The latest [`Levels`], shared between the thread that analyses sound and the effects. If nothing
/// has arrived for a moment (nothing is playing: Windows sends no audio then) the sound counts as silence.
#[derive(Debug, Default)]
pub struct AudioFeed {
    latest: Mutex<Option<(Levels, Instant)>>,
}

impl AudioFeed {
    pub fn set(&self, levels: Levels) {
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some((levels, Instant::now()));
    }

    /// The latest levels if they are no older than `max_age`, otherwise silence.
    pub fn fresh(&self, max_age: Duration) -> Levels {
        match *self.latest.lock().unwrap_or_else(|e| e.into_inner()) {
            Some((levels, at)) if at.elapsed() <= max_age => levels,
            _ => Levels::default(),
        }
    }

    /// How long ago the levels were last set, if ever.
    pub fn age(&self) -> Option<Duration> {
        self.latest.lock().unwrap_or_else(|e| e.into_inner()).map(|(_, at)| at.elapsed())
    }

    /// Forgets the levels, so the sound counts as silence at once.
    pub fn clear(&self) {
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// A radix-2 fast Fourier transform of a fixed size.
pub struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
    reverse: Vec<usize>,
}

impl Fft {
    /// `n` must be a power of two.
    pub fn new(n: usize) -> Self {
        assert!(n.is_power_of_two() && n >= 2, "an FFT size must be a power of two");
        let bits = n.trailing_zeros();
        let reverse = (0..n).map(|i| i.reverse_bits() >> (usize::BITS - bits)).collect();
        let (cos, sin) = (0..n / 2)
            .map(|k| {
                let angle = -2.0 * std::f32::consts::PI * k as f32 / n as f32;
                (angle.cos(), angle.sin())
            })
            .unzip();
        Self { n, cos, sin, reverse }
    }

    /// Transforms `re` and `im` (both of length `n`) in place.
    pub fn transform(&self, re: &mut [f32], im: &mut [f32]) {
        assert!(re.len() == self.n && im.len() == self.n);
        for i in 0..self.n {
            let j = self.reverse[i];
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut size = 2;
        while size <= self.n {
            let half = size / 2;
            let step = self.n / size;
            for start in (0..self.n).step_by(size) {
                for k in 0..half {
                    let (wr, wi) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + half);
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            size *= 2;
        }
    }
}

/// Turns a stream of mono samples (-1 to 1) into [`Levels`].
pub struct Analyzer {
    fft: Fft,
    window: Vec<f32>,
    /// The latest `FFT_SIZE` samples.
    frame: Vec<f32>,
    /// Samples that have not made a whole hop yet.
    pending: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    /// FFT bin where each band starts; one more entry marks where the last ends.
    edges: [usize; BANDS + 1],
    /// Weights that even out a spectrum that is naturally much stronger at the bottom.
    tilt: [f32; BANDS],
    spectrum_ref: f32,
    level_ref: f32,
    bass_average: f32,
    since_beat: u32,
    beat: f32,
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(8000) as f32;
        let nyquist = rate / 2.0;
        let top = HIGHEST_HZ.min(nyquist * 0.9);
        let frequency = |i: usize| LOWEST_HZ * (top / LOWEST_HZ).powf(i as f32 / BANDS as f32);
        let bin = |hz: f32| ((hz * FFT_SIZE as f32 / rate).round() as usize).clamp(1, FFT_SIZE / 2 - 1);
        let mut edges = [0usize; BANDS + 1];
        for (i, edge) in edges.iter_mut().enumerate() {
            *edge = bin(frequency(i));
        }
        // Every band gets at least one bin, however crowded the bottom is.
        for i in 1..=BANDS {
            edges[i] = edges[i].max(edges[i - 1] + 1);
        }
        let mut tilt = [1.0f32; BANDS];
        for (i, t) in tilt.iter_mut().enumerate() {
            let centre = (frequency(i) * frequency(i + 1)).sqrt();
            *t = (centre / 400.0).sqrt().clamp(0.5, 3.0);
        }
        let window = (0..FFT_SIZE).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FFT_SIZE as f32).cos()).collect();
        Self {
            fft: Fft::new(FFT_SIZE),
            window,
            frame: vec![0.0; FFT_SIZE],
            pending: Vec::with_capacity(HOP * 2),
            re: vec![0.0; FFT_SIZE],
            im: vec![0.0; FFT_SIZE],
            edges,
            tilt,
            spectrum_ref: SPECTRUM_FLOOR,
            level_ref: LEVEL_FLOOR,
            bass_average: 0.0,
            since_beat: BEAT_COOLDOWN,
            beat: 0.0,
        }
    }

    /// The FFT bin each band starts at (and, last, where the final band ends). For tests and tuning.
    pub fn band_edges(&self) -> [usize; BANDS + 1] {
        self.edges
    }

    /// Takes more samples. Returns the levels as of the last whole hop, or `None` if there was not
    /// enough sound yet for a new analysis.
    pub fn push(&mut self, mono: &[f32]) -> Option<Levels> {
        self.pending.extend(mono.iter().map(|s| if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 }));
        let mut latest = None;
        while self.pending.len() >= HOP {
            self.frame.copy_within(HOP.., 0);
            let tail = FFT_SIZE - HOP;
            self.frame[tail..].copy_from_slice(&self.pending[..HOP]);
            self.pending.drain(..HOP);
            latest = Some(self.analyse());
        }
        latest
    }

    fn analyse(&mut self) -> Levels {
        let rms = (self.frame.iter().map(|s| s * s).sum::<f32>() / FFT_SIZE as f32).sqrt();
        for i in 0..FFT_SIZE {
            self.re[i] = self.frame[i] * self.window[i];
            self.im[i] = 0.0;
        }
        self.fft.transform(&mut self.re, &mut self.im);

        // Amplitude per band: the loudest bin in it, scaled so a full-scale sine reads about 1.
        let scale = 4.0 / FFT_SIZE as f32;
        let mut raw = [0.0f32; BANDS];
        for (b, value) in raw.iter_mut().enumerate() {
            let peak = (self.edges[b]..self.edges[b + 1])
                .map(|k| (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt())
                .fold(0.0f32, f32::max);
            *value = peak * scale * self.tilt[b];
        }

        // Automatic gain: follow the loudest recent band, falling slowly, never below the floor.
        let loudest = raw.iter().copied().fold(0.0f32, f32::max);
        self.spectrum_ref = (self.spectrum_ref * GAIN_FALL).max(loudest).max(SPECTRUM_FLOOR);
        self.level_ref = (self.level_ref * GAIN_FALL).max(rms).max(LEVEL_FLOOR);

        let silent = rms < 1e-4;
        let mut bands = [0.0f32; BANDS];
        if !silent {
            for (b, v) in bands.iter_mut().enumerate() {
                // Below the floor is silence, whatever the reference is; above it, relative to the loudest.
                let above = ((raw[b] - SPECTRUM_FLOOR * 0.5) / (self.spectrum_ref - SPECTRUM_FLOOR * 0.5)).clamp(0.0, 1.0);
                *v = above.sqrt();
            }
        }
        let level = if silent { 0.0 } else { (rms / self.level_ref).clamp(0.0, 1.0) };
        // A group's strength: the root of the mean of squares, so one strong band counts for more than
        // a plain average would give it, while a spread of bands still reads stronger than one.
        let strength =
            |range: std::ops::Range<usize>| (range.clone().map(|i| bands[i] * bands[i]).sum::<f32>() / range.len() as f32).sqrt();
        let (bass, mid, treble) = (strength(0..5), strength(5..11), strength(11..BANDS));

        // A beat: the bass leaps over its recent average.
        self.since_beat = self.since_beat.saturating_add(1);
        let leaps = bass > self.bass_average * BEAT_RATIO + BEAT_MARGIN && bass >= BEAT_MIN_BASS;
        if leaps && self.since_beat >= BEAT_COOLDOWN {
            self.beat = 1.0;
            self.since_beat = 0;
        } else {
            self.beat *= BEAT_FALL;
        }
        // The average climbs quickly (so a note that starts and then holds is one beat, not several)
        // and falls slowly (so it has faded by the time the next kick comes).
        let pull = if bass > self.bass_average { 0.25 } else { 0.05 };
        self.bass_average += (bass - self.bass_average) * pull;

        Levels { level, bass, mid, treble, beat: if silent { 0.0 } else { self.beat }, bands }
    }
}

/// A generator of music-like sound for demos and tests: a bass drum on every beat, a bass note that
/// follows a short pattern, a wandering lead and some hi-hats. Not a recording of anything.
pub struct DemoSound {
    rate: f32,
    sample: u64,
    bpm: f32,
}

impl DemoSound {
    pub fn new(sample_rate: u32, bpm: f32) -> Self {
        Self { rate: sample_rate.max(8000) as f32, sample: 0, bpm: bpm.clamp(40.0, 220.0) }
    }

    /// The next `n` mono samples.
    pub fn next_block(&mut self, n: usize) -> Vec<f32> {
        let tau = std::f32::consts::TAU;
        let beat_len = self.rate * 60.0 / self.bpm;
        (0..n)
            .map(|_| {
                let t = self.sample as f32 / self.rate;
                let into_beat = (self.sample as f32 % beat_len) / self.rate;
                let beat_no = (self.sample as f32 / beat_len) as u32;
                // Kick: a sine that drops from 150 Hz to 50 Hz while it fades.
                let kick =
                    (tau * (50.0 * into_beat + 100.0 * (1.0 - (-into_beat * 30.0).exp()) / 30.0)).sin() * (-into_beat * 9.0).exp() * 0.7;
                // Bass note, changing every bar of four beats.
                let bass_hz = [55.0, 55.0, 65.4, 49.0][((beat_no / 4) % 4) as usize];
                let bass = (tau * bass_hz * t).sin() * 0.18;
                // A lead that wanders between notes.
                let lead_hz = 440.0 * 2f32.powf(([0.0, 3.0, 7.0, 10.0, 7.0, 3.0][((t * 3.0) as usize) % 6]) / 12.0);
                let lead = (tau * lead_hz * t).sin() * 0.12;
                // Hi-hat on the off-beat: a short burst of high-frequency noise (a cheap hash, not random).
                let off = (into_beat - 0.5 * 60.0 / self.bpm).max(0.0);
                let noise = ((self.sample.wrapping_mul(2_654_435_761) >> 7) & 0xffff) as f32 / 32768.0 - 1.0;
                let hat = noise * (-off * 60.0).exp() * 0.12 * if off > 0.0 { 1.0 } else { 0.0 };
                self.sample += 1;
                (kick + bass + lead + hat).clamp(-1.0, 1.0)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn sine(hz: f32, amplitude: f32, seconds: f32, rate: u32) -> Vec<f32> {
        (0..(seconds * rate as f32) as usize).map(|i| amplitude * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin()).collect()
    }

    /// The levels after feeding all of `samples`.
    fn settle(a: &mut Analyzer, samples: &[f32]) -> Levels {
        let mut last = Levels::default();
        for chunk in samples.chunks(441) {
            if let Some(l) = a.push(chunk) {
                last = l;
            }
        }
        last
    }

    fn loudest_band(l: &Levels) -> usize {
        l.bands.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, _)| i).unwrap()
    }

    #[test]
    fn the_fft_puts_a_sine_in_the_right_bin_and_keeps_its_size() {
        let n = 1024;
        let fft = Fft::new(n);
        // 64 cycles over the window: exactly bin 64.
        let mut re: Vec<f32> = (0..n).map(|i| (std::f32::consts::TAU * 64.0 * i as f32 / n as f32).sin()).collect();
        let mut im = vec![0.0; n];
        fft.transform(&mut re, &mut im);
        let mags: Vec<f32> = (0..n / 2).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).collect();
        let peak = mags.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
        assert_eq!(peak.0, 64);
        assert!((peak.1 - n as f32 / 2.0).abs() < 0.5, "a unit sine has magnitude n/2, got {}", peak.1);
        assert!(mags.iter().enumerate().filter(|(k, _)| *k != 64).all(|(_, m)| *m < 0.01), "nothing leaks into other bins");
    }

    #[test]
    fn the_fft_of_a_constant_is_all_in_bin_zero() {
        let fft = Fft::new(16);
        let (mut re, mut im) = (vec![1.0; 16], vec![0.0; 16]);
        fft.transform(&mut re, &mut im);
        assert!((re[0] - 16.0).abs() < 1e-4);
        assert!(re[1..].iter().chain(im.iter()).all(|v| v.abs() < 1e-4));
    }

    #[test]
    #[should_panic(expected = "power of two")]
    fn an_fft_size_must_be_a_power_of_two() {
        let _ = Fft::new(1000);
    }

    #[test]
    fn bands_run_up_from_low_to_high_with_room_in_each() {
        for rate in [22_050, 44_100, 48_000, 96_000, 192_000] {
            let edges = Analyzer::new(rate).band_edges();
            assert!(edges.windows(2).all(|w| w[1] > w[0]), "{rate}: {edges:?}");
            assert!(*edges.last().unwrap() < FFT_SIZE / 2, "{rate}: the top band stays under half the sample rate");
        }
    }

    #[test]
    fn silence_is_zero_everywhere() {
        let mut a = Analyzer::new(RATE);
        let l = settle(&mut a, &vec![0.0; RATE as usize]);
        assert_eq!(l, Levels::default());
        // Faint noise is not turned into movement either.
        let noise: Vec<f32> =
            (0..RATE as usize).map(|i| ((i.wrapping_mul(2_654_435_761) >> 5) & 0xff) as f32 / 255.0 * 0.0006 - 0.0003).collect();
        let l = settle(&mut a, &noise);
        assert!(l.level < 0.2 && l.bands.iter().all(|b| *b < 0.4), "{l:?}");
    }

    #[test]
    fn a_low_tone_is_bass_and_a_high_tone_is_treble() {
        let mut a = Analyzer::new(RATE);
        let low = settle(&mut a, &sine(70.0, 0.5, 1.5, RATE));
        assert!(low.bass > 0.5 && low.treble < 0.15, "{low:?}");
        assert!(loudest_band(&low) < 4, "the loudest band is a low one: {}", loudest_band(&low));

        let mut a = Analyzer::new(RATE);
        let high = settle(&mut a, &sine(9000.0, 0.5, 1.5, RATE));
        assert!(high.treble > 0.4 && high.bass < 0.15, "{high:?}");
        assert!(loudest_band(&high) >= 11, "the loudest band is a high one: {}", loudest_band(&high));
    }

    #[test]
    fn a_higher_tone_lights_a_higher_band() {
        let mut found = Vec::new();
        for hz in [100.0, 300.0, 1000.0, 3000.0, 8000.0] {
            let mut a = Analyzer::new(RATE);
            found.push(loudest_band(&settle(&mut a, &sine(hz, 0.5, 1.5, RATE))));
        }
        assert!(found.windows(2).all(|w| w[1] > w[0]), "{found:?}");
    }

    #[test]
    fn the_same_tone_at_any_volume_moves_the_lights_about_the_same() {
        let level_of = |amplitude: f32| {
            let mut a = Analyzer::new(RATE);
            settle(&mut a, &sine(440.0, amplitude, 3.0, RATE)).level
        };
        let (quiet, loud) = (level_of(0.05), level_of(0.8));
        assert!(quiet > 0.7 && loud > 0.7, "quiet {quiet}, loud {loud}");
        assert!((quiet - loud).abs() < 0.25);
    }

    #[test]
    fn a_louder_passage_after_a_quiet_one_is_louder() {
        let mut a = Analyzer::new(RATE);
        let quiet = settle(&mut a, &sine(440.0, 0.05, 2.0, RATE)).level;
        let burst = settle(&mut a, &sine(440.0, 0.8, 0.3, RATE)).level;
        let after = settle(&mut a, &sine(440.0, 0.05, 0.3, RATE)).level;
        assert!(burst >= quiet - 0.05, "the burst is at least as loud");
        assert!(after < burst - 0.2, "right after the burst the quiet tone reads lower: {after} vs {burst}");
    }

    fn beats_in(samples: &[f32]) -> usize {
        let mut a = Analyzer::new(RATE);
        let mut beats = 0;
        let mut was_up = false;
        for chunk in samples.chunks(HOP) {
            if let Some(l) = a.push(chunk) {
                let up = l.beat > 0.99;
                if up && !was_up {
                    beats += 1;
                }
                was_up = up;
            }
        }
        beats
    }

    #[test]
    fn a_steady_drum_beat_is_found_and_a_steady_tone_has_none() {
        // 120 beats a minute for 8 seconds: 16 kicks (the first few are needed to learn the average).
        let mut demo = DemoSound::new(RATE, 120.0);
        let beats = beats_in(&demo.next_block(RATE as usize * 8));
        assert!((10..=17).contains(&beats), "found {beats} beats in 16 kicks");
        assert!(beats_in(&sine(220.0, 0.5, 6.0, RATE)) <= 1, "a held note may start once, then there is nothing more to find");
    }

    #[test]
    fn a_beat_decays_between_kicks() {
        let mut a = Analyzer::new(RATE);
        let mut demo = DemoSound::new(RATE, 90.0);
        let mut max = 0.0f32;
        let mut min_after = 1.0f32;
        for chunk in demo.next_block(RATE as usize * 6).chunks(HOP) {
            if let Some(l) = a.push(chunk) {
                if l.beat >= 0.99 {
                    max = 1.0;
                }
                if max >= 1.0 {
                    min_after = min_after.min(l.beat);
                }
            }
        }
        assert!(min_after < 0.2, "between beats the pulse fades, lowest {min_after}");
    }

    #[test]
    fn nonsense_samples_do_not_break_it() {
        let mut a = Analyzer::new(RATE);
        let mut junk = sine(440.0, 0.5, 0.5, RATE);
        junk[10] = f32::NAN;
        junk[20] = f32::INFINITY;
        junk[30] = 1e30;
        let l = settle(&mut a, &junk);
        assert!(l.level.is_finite() && l.bands.iter().all(|b| b.is_finite() && (0.0..=1.0).contains(b)), "{l:?}");
        assert!(a.push(&[]).is_none(), "no samples, no analysis");
        assert!(Analyzer::new(0).push(&vec![0.1; HOP]).is_some(), "a nonsense sample rate is replaced by a sane one");
    }

    #[test]
    fn it_works_at_other_sample_rates() {
        for rate in [22_050u32, 44_100, 96_000] {
            let mut a = Analyzer::new(rate);
            let l = settle(&mut a, &sine(1000.0, 0.5, 1.5, rate));
            assert!(l.level > 0.5 && loudest_band(&l) >= 5 && loudest_band(&l) <= 10, "{rate}: {l:?} band {}", loudest_band(&l));
        }
    }

    #[test]
    fn the_feed_gives_silence_when_nothing_has_arrived_lately() {
        let feed = AudioFeed::default();
        assert_eq!(feed.fresh(Duration::from_secs(1)), Levels::default());
        assert!(feed.age().is_none());
        let loud = Levels { level: 0.9, bass: 0.8, ..Levels::default() };
        feed.set(loud);
        assert_eq!(feed.fresh(Duration::from_secs(5)), loud);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(feed.fresh(Duration::from_millis(5)), Levels::default(), "too old counts as silence");
        assert!(feed.age().unwrap() >= Duration::from_millis(30));
        feed.set(loud);
        feed.clear();
        assert_eq!(feed.fresh(Duration::from_secs(5)), Levels::default());
    }

    #[test]
    fn the_demo_sound_is_music_like_and_stays_in_range() {
        let mut demo = DemoSound::new(RATE, 128.0);
        let block = demo.next_block(RATE as usize * 4);
        assert!(block.iter().all(|s| (-1.0..=1.0).contains(s)));
        assert!(block.iter().any(|s| s.abs() > 0.5), "the kick is loud");
        let mut a = Analyzer::new(RATE);
        let l = settle(&mut a, &block);
        assert!(l.bands.iter().filter(|b| **b > 0.1).count() >= 3, "it spreads over several bands: {l:?}");
    }
}
