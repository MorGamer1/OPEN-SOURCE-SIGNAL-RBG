//! Listening to the sound playing on the computer, for the effects that follow it.
//!
//! The manager listens only while something needs it: when no shown layer follows sound, nothing is
//! captured and no microphone-style indicator is lit. The engine tells it every frame
//! ([`AudioManager::set_wanted`]); it starts and stops its capture thread on the change.
//!
//! There are two sources:
//!
//! * **System sound**: what is being played through the default output device (on Windows, a WASAPI
//!   loopback stream; see `audio_windows.rs`). Other systems build without it and say so.
//! * **Demo sound**: a made-up piece of music, so the effects can be tried (and tested) with no
//!   sound at all.
//!
//! Capture runs on its own thread and publishes [`Levels`](lumen_core::Levels) to the
//! [`AudioFeed`] the effects read.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use lumen_core::audio::{Analyzer, DemoSound, HOP};
use lumen_core::AudioFeed;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

#[cfg(windows)]
mod windows;

const DEMO_RATE: u32 = 48_000;
const DEMO_BPM: f32 = 118.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioSource {
    /// The sound playing through the default output device.
    #[default]
    System,
    /// A made-up piece of music.
    Demo,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    pub source: AudioSource,
}

/// What the UI is told about listening.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AudioStatus {
    pub source: AudioSource,
    /// Whether this build of OpenLumen can listen to that source at all.
    pub available: bool,
    /// Whether it is listening right now (a layer that follows sound is shown).
    pub active: bool,
    /// What it is listening to, once it is.
    pub device: Option<String>,
    /// Why it is not working, in words.
    pub message: Option<String>,
}

/// What a capture thread tells the manager.
#[derive(Debug)]
pub(crate) enum Report {
    Listening(String),
    Trouble(String),
}

struct Shared {
    source: AudioSource,
    /// Counts capture runs, so a thread that was stopped cannot report over its successor.
    generation: u64,
    /// Set while a capture thread should be running; flipped to ask it to stop.
    stop: Option<Arc<AtomicBool>>,
    device: Option<String>,
    message: Option<String>,
}

pub struct AudioManager {
    feed: Arc<AudioFeed>,
    wanted: AtomicBool,
    shared: Arc<Mutex<Shared>>,
    changes: broadcast::Sender<()>,
}

fn lock(m: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether this build can listen to `source`.
fn possible(source: AudioSource) -> bool {
    match source {
        AudioSource::Demo => true,
        AudioSource::System => cfg!(windows),
    }
}

impl AudioManager {
    pub fn new(source: AudioSource, changes: broadcast::Sender<()>) -> Arc<Self> {
        Arc::new(Self {
            feed: Arc::default(),
            wanted: AtomicBool::new(false),
            shared: Arc::new(Mutex::new(Shared { source, generation: 0, stop: None, device: None, message: None })),
            changes,
        })
    }

    /// Where the effects read the levels.
    pub fn feed(&self) -> Arc<AudioFeed> {
        self.feed.clone()
    }

    /// Says whether anything shown follows sound. Cheap to call every frame: it only does work when
    /// the answer changes.
    pub fn set_wanted(&self, wanted: bool) {
        if self.wanted.swap(wanted, Ordering::AcqRel) != wanted {
            self.reconcile();
        }
    }

    /// Switches what is listened to. Takes effect at once if it is listening.
    pub fn set_source(&self, source: AudioSource) {
        {
            let mut shared = lock(&self.shared);
            if shared.source == source {
                return;
            }
            shared.source = source;
            self.stop_locked(&mut shared);
        }
        self.reconcile();
        let _ = self.changes.send(());
    }

    pub fn source(&self) -> AudioSource {
        lock(&self.shared).source
    }

    pub fn status(&self) -> AudioStatus {
        let shared = lock(&self.shared);
        AudioStatus {
            source: shared.source,
            available: possible(shared.source),
            active: shared.stop.is_some() && shared.device.is_some(),
            device: shared.device.clone(),
            message: shared.message.clone(),
        }
    }

    /// Stops listening (the daemon is shutting down).
    pub fn shutdown(&self) {
        self.wanted.store(false, Ordering::Release);
        let mut shared = lock(&self.shared);
        self.stop_locked(&mut shared);
    }

    /// Starts or stops listening so that it matches `wanted`.
    fn reconcile(&self) {
        let wanted = self.wanted.load(Ordering::Acquire);
        let mut shared = lock(&self.shared);
        match (wanted, shared.stop.is_some()) {
            (true, false) => self.start_locked(&mut shared),
            (false, true) => self.stop_locked(&mut shared),
            // Nothing was running, but an attempt that failed left its message: it goes with the attempt.
            (false, false) => {
                if shared.message.take().is_none() {
                    return;
                }
            }
            _ => return,
        }
        drop(shared);
        let _ = self.changes.send(());
    }

    fn stop_locked(&self, shared: &mut Shared) {
        if let Some(stop) = shared.stop.take() {
            stop.store(true, Ordering::Release);
        }
        shared.generation += 1;
        shared.device = None;
        shared.message = None;
        self.feed.clear();
    }

    fn start_locked(&self, shared: &mut Shared) {
        shared.generation += 1;
        shared.device = None;
        shared.message = None;
        let source = shared.source;
        if !possible(source) {
            shared.message = Some(
                "Listening to the sound playing on this computer is only built into the Windows version of OpenLumen. \
                 Choose Demo sound to try the sound effects."
                    .into(),
            );
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        shared.stop = Some(stop.clone());
        let (generation, feed, state, changes) = (shared.generation, self.feed.clone(), self.shared.clone(), self.changes.clone());
        let report = move |what: Report| {
            let mut shared = lock(&state);
            if shared.generation != generation {
                return; // a newer run (or a stop) has taken over
            }
            match what {
                Report::Listening(device) => {
                    shared.device = Some(device);
                    shared.message = None;
                }
                Report::Trouble(why) => {
                    shared.device = None;
                    shared.message = Some(why);
                }
            }
            drop(shared);
            let _ = changes.send(());
        };
        let spawned = std::thread::Builder::new().name("lumen-audio".into()).spawn(move || match source {
            AudioSource::Demo => demo(feed, stop, report),
            AudioSource::System => system(feed, stop, report),
        });
        if let Err(e) = spawned {
            shared.stop = None;
            shared.message = Some(format!("Could not start listening: {e}"));
        }
    }
}

#[cfg(windows)]
fn system(feed: Arc<AudioFeed>, stop: Arc<AtomicBool>, report: impl Fn(Report)) {
    windows::run(feed, stop, report);
}

#[cfg(not(windows))]
fn system(_feed: Arc<AudioFeed>, _stop: Arc<AtomicBool>, report: impl Fn(Report)) {
    report(Report::Trouble("Listening to the sound playing on this computer is not built into this version.".into()));
}

/// Plays the demo music into the analyzer at real-time speed.
fn demo(feed: Arc<AudioFeed>, stop: Arc<AtomicBool>, report: impl Fn(Report)) {
    report(Report::Listening("Demo sound".into()));
    let mut sound = DemoSound::new(DEMO_RATE, DEMO_BPM);
    let mut analyzer = Analyzer::new(DEMO_RATE);
    let period = Duration::from_secs_f64(HOP as f64 / f64::from(DEMO_RATE));
    let mut next = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if let Some(levels) = analyzer.push(&sound.next_block(HOP)) {
            feed.set(levels);
        }
        next += period;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > Duration::from_millis(250) {
            next = now; // far behind (the machine was busy): do not rush to catch up
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn manager(source: AudioSource) -> Arc<AudioManager> {
        AudioManager::new(source, broadcast::channel(16).0)
    }

    fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn nothing_is_captured_until_a_layer_needs_sound() {
        let m = manager(AudioSource::Demo);
        let status = m.status();
        assert!(!status.active && status.device.is_none() && status.message.is_none());
        assert!(status.available);
        std::thread::sleep(Duration::from_millis(100));
        assert!(m.feed().age().is_none(), "no analysis ran");
    }

    #[test]
    fn the_demo_source_feeds_the_effects_while_wanted_and_stops_when_not() {
        let m = manager(AudioSource::Demo);
        m.set_wanted(true);
        wait_for("the demo to start", || m.status().active);
        assert_eq!(m.status().device.as_deref(), Some("Demo sound"));
        wait_for("sound levels", || m.feed().fresh(Duration::from_millis(200)).level > 0.0);

        m.set_wanted(false);
        assert!(!m.status().active, "stopped");
        assert_eq!(m.feed().fresh(Duration::from_secs(5)), lumen_core::Levels::default(), "and the last levels are forgotten at once");
        std::thread::sleep(Duration::from_millis(150));
        assert!(m.feed().age().is_none(), "the thread really stopped: nothing new arrived");
    }

    #[test]
    fn switching_the_source_while_listening_restarts_it() {
        let m = manager(AudioSource::Demo);
        m.set_wanted(true);
        wait_for("the demo", || m.status().active);
        m.set_source(if cfg!(windows) { AudioSource::System } else { AudioSource::Demo });
        // On other systems there is no second source to switch to; the status stays sensible.
        if !cfg!(windows) {
            wait_for("the demo again", || m.status().active);
        }
        m.shutdown();
        assert!(!m.status().active);
    }

    #[test]
    fn the_system_source_says_plainly_when_this_build_cannot_listen() {
        if cfg!(windows) {
            return; // there it really tries
        }
        let m = manager(AudioSource::System);
        assert!(!m.status().available);
        m.set_wanted(true);
        let status = m.status();
        assert!(!status.active && status.device.is_none());
        let message = status.message.expect("it says why");
        assert!(message.contains("Windows") && message.contains("Demo sound"), "{message}");
        m.set_wanted(false);
        assert!(m.status().message.is_none(), "the message goes with the attempt");
    }

    #[test]
    fn asking_again_for_what_is_already_so_changes_nothing() {
        let m = manager(AudioSource::Demo);
        m.set_wanted(false);
        m.set_wanted(true);
        wait_for("start", || m.status().active);
        let generation = lock(&m.shared).generation;
        m.set_wanted(true);
        m.set_source(AudioSource::Demo);
        assert_eq!(lock(&m.shared).generation, generation, "no restart");
        m.shutdown();
    }

    #[test]
    fn a_stopped_run_cannot_report_over_a_new_one() {
        let m = manager(AudioSource::Demo);
        m.set_wanted(true);
        wait_for("start", || m.status().active);
        m.set_wanted(false);
        m.set_wanted(true);
        wait_for("restart", || m.status().active);
        assert_eq!(m.status().device.as_deref(), Some("Demo sound"));
        m.shutdown();
        std::thread::sleep(Duration::from_millis(80));
        assert!(!m.status().active && m.status().device.is_none(), "an old thread finishing late does not bring it back");
    }

    #[test]
    fn the_source_is_written_in_lowercase() {
        assert_eq!(serde_json::to_string(&AudioSource::Demo).unwrap(), "\"demo\"");
        let c: AudioConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(c.source, AudioSource::System, "the default is the real sound");
        assert!(serde_json::from_str::<AudioConfig>(r#"{"source": "microphone"}"#).is_err());
    }
}
