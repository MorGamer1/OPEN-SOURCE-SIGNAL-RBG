//! Shared, debounced persistence of the settings file.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::Notify;

use crate::config::Config;

pub struct Persist {
    path: Option<PathBuf>,
    config: Mutex<Config>,
    dirty: Notify,
}

impl Persist {
    /// `path = None` keeps everything in memory (tests, `--no-save`).
    pub fn new(path: Option<PathBuf>, mut config: Config) -> Arc<Self> {
        config.normalize();
        Arc::new(Self { path, config: Mutex::new(config), dirty: Notify::new() })
    }

    /// The folder the settings file is in, where other saved things (pictures) go too.
    /// `None` when nothing is saved to disk.
    pub fn data_dir(&self) -> Option<PathBuf> {
        self.path.as_ref().and_then(|p| p.parent()).map(PathBuf::from)
    }

    fn lock(&self) -> MutexGuard<'_, Config> {
        self.config.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self) -> Config {
        self.lock().clone()
    }

    pub fn read<R>(&self, f: impl FnOnce(&Config) -> R) -> R {
        f(&self.lock())
    }

    /// Changes the settings and schedules a save.
    pub fn update(&self, f: impl FnOnce(&mut Config)) {
        {
            let mut cfg = self.lock();
            f(&mut cfg);
            cfg.normalize();
        }
        self.dirty.notify_one();
    }

    /// Writes the file now. A no-op without a path.
    pub fn flush(&self) -> anyhow::Result<()> {
        match &self.path {
            Some(path) => self.get().save(path),
            None => Ok(()),
        }
    }

    /// Background task: waits for changes, lets a burst settle (a slider drag is dozens of
    /// updates), then writes once.
    pub async fn run_saver(self: Arc<Self>) {
        loop {
            self.dirty.notified().await;
            tokio::time::sleep(Duration::from_millis(400)).await;
            let me = self.clone();
            match tokio::task::spawn_blocking(move || me.flush()).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!("could not save settings: {e:#}"),
                Err(e) => tracing::warn!("settings writer failed: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("openlumen-persist-{tag}-{}", std::process::id())).join("config.json")
    }

    #[test]
    fn update_normalizes_and_flush_writes() {
        let path = temp_path("flush");
        let p = Persist::new(Some(path.clone()), Config::default());
        p.update(|c| {
            c.fps = 100_000;
            c.brightness = 0.25;
        });
        assert_eq!(p.read(|c| c.fps), 240);
        p.flush().unwrap();
        let back = Config::load(&path).unwrap();
        assert_eq!((back.fps, back.brightness), (240, 0.25));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn without_a_path_flush_is_a_no_op() {
        let p = Persist::new(None, Config::default());
        p.update(|c| c.fps = 30);
        p.flush().unwrap();
        assert_eq!(p.get().fps, 30);
    }

    #[tokio::test]
    async fn saver_coalesces_a_burst_into_a_write() {
        let path = temp_path("saver");
        let p = Persist::new(Some(path.clone()), Config::default());
        let saver = tokio::spawn(p.clone().run_saver());
        for i in 0..50 {
            p.update(|c| c.brightness = i as f32 / 100.0);
        }
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let back = Config::load(&path).unwrap();
        assert!((back.brightness - 0.49).abs() < 1e-6, "{}", back.brightness);
        saver.abort();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
