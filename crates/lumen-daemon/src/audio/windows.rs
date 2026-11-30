//! Listening to what the computer is playing, on Windows.
//!
//! A WASAPI "loopback" stream records whatever goes to an output device: handing cpal an output
//! device as if it were an input turns that on by itself. It follows the default output device, so
//! plugging in headphones moves it along (checked every couple of seconds), and it starts again if
//! the stream breaks.
//!
//! **This file has been compiled but never run on a Windows machine by its author.** If listening
//! does not work, the message the UI shows says what Windows or cpal answered.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use lumen_core::audio::Analyzer;
use lumen_core::AudioFeed;

use super::Report;

/// How often to check that the default output device is still the one being listened to.
const DEVICE_CHECK: Duration = Duration::from_secs(2);
const RETRY_AFTER: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(50);

pub(super) fn run(feed: Arc<AudioFeed>, stop: Arc<AtomicBool>, report: impl Fn(Report)) {
    let host = cpal::default_host();
    while !stop.load(Ordering::Acquire) {
        match listen(&host, &feed, &stop, &report) {
            Ok(Heard::Stopped) => return,
            // The stream broke or the default device changed: listen again, quietly.
            Ok(Heard::Restart) => {}
            Err(why) => {
                report(Report::Trouble(why));
                sleep_unless_stopped(&stop, RETRY_AFTER);
            }
        }
        if stop.load(Ordering::Acquire) {
            return;
        }
    }
}

enum Heard {
    Stopped,
    Restart,
}

fn sleep_unless_stopped(stop: &AtomicBool, wait: Duration) {
    let until = Instant::now() + wait;
    while Instant::now() < until && !stop.load(Ordering::Acquire) {
        std::thread::sleep(POLL);
    }
}

/// Listens to the default output device until told to stop, or until it has to start over.
fn listen(host: &cpal::Host, feed: &Arc<AudioFeed>, stop: &AtomicBool, report: &impl Fn(Report)) -> Result<Heard, String> {
    let device = host
        .default_output_device()
        .ok_or("No sound output device was found. Plug in speakers or headphones, or turn one on in Windows sound settings.")?;
    let name = device.to_string();
    let id = device.id().ok();
    // An output device used as an input records what it plays (loopback). Fall back to its output
    // format, which is the format the loopback stream has.
    let supported = if device.supports_input() { device.default_input_config() } else { device.default_output_config() }
        .map_err(|e| format!("Windows would not say what sound format \"{name}\" uses: {e}"))?;
    let (format, config) = (supported.sample_format(), supported.config());

    let broken = Arc::new(AtomicBool::new(false));
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &config, feed, &broken),
        SampleFormat::I16 => build::<i16>(&device, &config, feed, &broken),
        SampleFormat::I32 => build::<i32>(&device, &config, feed, &broken),
        SampleFormat::I8 => build::<i8>(&device, &config, feed, &broken),
        other => return Err(format!("\"{name}\" uses a sound format OpenLumen cannot read yet ({other}).")),
    }
    .map_err(|e| format!("Could not listen to \"{name}\": {e}"))?;
    stream.play().map_err(|e| format!("Could not start listening to \"{name}\": {e}"))?;
    tracing::info!("listening to the sound playing on \"{name}\" ({} Hz, {} channels)", config.sample_rate, config.channels);
    report(Report::Listening(name));

    let mut next_check = Instant::now() + DEVICE_CHECK;
    loop {
        if stop.load(Ordering::Acquire) {
            drop(stream);
            return Ok(Heard::Stopped);
        }
        if broken.load(Ordering::Acquire) {
            drop(stream);
            return Ok(Heard::Restart);
        }
        if Instant::now() >= next_check {
            next_check = Instant::now() + DEVICE_CHECK;
            let now_default = host.default_output_device().and_then(|d| d.id().ok());
            if now_default != id {
                drop(stream);
                return Ok(Heard::Restart);
            }
        }
        std::thread::sleep(POLL);
    }
}

/// Builds the stream for one sample type. Every callback mixes the channels down to mono and hands
/// the samples to the analyzer; each finished analysis goes to the feed.
fn build<T>(device: &cpal::Device, config: &StreamConfig, feed: &Arc<AudioFeed>, broken: &Arc<AtomicBool>) -> Result<Stream, cpal::Error>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let mut analyzer = Analyzer::new(config.sample_rate);
    let feed = feed.clone();
    let mut mono: Vec<f32> = Vec::new();
    let broken = broken.clone();
    device.build_input_stream(
        *config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            mono.clear();
            for frame in data.chunks(channels) {
                let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
                mono.push(sum / frame.len() as f32);
            }
            if let Some(levels) = analyzer.push(&mono) {
                feed.set(levels);
            }
        },
        move |error| match error.kind() {
            // The stream was moved along by Windows, or it ran a little behind: nothing to do.
            ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied => {}
            _ => {
                tracing::warn!("the sound stream stopped: {error}");
                broken.store(true, Ordering::Release);
            }
        },
        None,
    )
}
