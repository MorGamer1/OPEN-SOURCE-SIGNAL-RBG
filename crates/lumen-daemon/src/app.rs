//! Wiring: builds every component, starts the server, and tears it all down again.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot, watch};
use tokio::task::JoinHandle;

use crate::api;
use crate::audio::AudioManager;
use crate::backends::Manager;
use crate::config::BackendConfig;
use crate::engine::{self, EngineHandle};
use crate::guard::Guard;
use crate::hub::Hub;
use crate::persist::Persist;
use crate::pictures::PictureStore;
use crate::scripts::ScriptStore;

/// Shared state of the HTTP layer.
pub struct App {
    pub engine: EngineHandle,
    pub manager: Arc<Manager>,
    pub persist: Arc<Persist>,
    /// Pictures for the image effect.
    pub pictures: Arc<PictureStore>,
    /// Listens to the sound playing on the computer, for the effects that follow it.
    pub audio: Arc<AudioManager>,
    /// The scripts people wrote, for the script effect.
    pub scripts: Arc<ScriptStore>,
    /// Pinged whenever anything the UI shows may have changed.
    pub changes: broadcast::Sender<()>,
    /// Binary preview frames (only produced while somebody is subscribed).
    pub preview: broadcast::Sender<Arc<Vec<u8>>>,
    /// Flips to true when the daemon is shutting down, so WebSockets let go.
    pub shutdown: watch::Sender<bool>,
}

#[derive(Default)]
pub struct StartOptions {
    /// Folder with the built web UI; `None` serves only the API.
    pub web_dir: Option<PathBuf>,
    /// Backends to run in addition to the saved ones. They are never written to the settings.
    pub extra_backends: Vec<BackendConfig>,
    /// Leave the devices as they are when the daemon stops, whatever the settings say.
    pub keep_lights: bool,
}

pub struct Daemon {
    pub app: Arc<App>,
    /// The address actually bound (useful when the configured port was 0).
    pub addr: SocketAddr,
    /// Whether to put devices back in their previous mode at shutdown.
    restore_on_exit: bool,
    stop_server: Option<oneshot::Sender<()>>,
    server: JoinHandle<()>,
    saver: JoinHandle<()>,
}

impl Daemon {
    pub async fn start(persist: Arc<Persist>, opts: StartOptions) -> anyhow::Result<Daemon> {
        let cfg = persist.get();
        let listen: SocketAddr = cfg
            .listen
            .parse()
            .with_context(|| format!("'{}' is not a valid listen address; use IP:PORT, for example 127.0.0.1:7878", cfg.listen))?;
        let listener =
            TcpListener::bind(listen).await.with_context(|| format!("cannot listen on {listen}; is OpenLumen already running?"))?;
        let addr = listener.local_addr()?;

        let hub = Arc::new(Hub::new());
        let (changes, _) = broadcast::channel(64);
        let (preview, _) = broadcast::channel(4);
        let pictures = Arc::new(PictureStore::new(persist.data_dir().map(|dir| dir.join("images"))));
        let loaded = pictures.load_all();
        if loaded > 0 {
            tracing::info!("loaded {loaded} picture(s)");
        }
        let scripts = Arc::new(ScriptStore::new(persist.data_dir().map(|dir| dir.join("scripts"))));
        let loaded = scripts.load_all();
        if loaded > 0 {
            tracing::info!("loaded {loaded} script(s)");
        }
        let audio = AudioManager::new(cfg.audio.source, changes.clone());
        let assets = lumen_core::Assets { audio: audio.feed(), scripts: scripts.library(), ..pictures.assets() };
        let engine = engine::start(hub.clone(), persist.clone(), changes.clone(), preview.clone(), assets, audio.clone())
            .context("starting the render thread")?;
        let manager = Arc::new(Manager::new(hub, changes.clone(), cfg.device_fps, cfg.splits.clone()));
        for backend in cfg.backends.iter().cloned() {
            let id = backend.id().to_string();
            if let Err(e) = manager.start(backend) {
                tracing::warn!("not starting backend '{id}': {e}");
            }
        }
        for backend in opts.extra_backends {
            let id = backend.id().to_string();
            if let Err(e) = manager.start_unsaved(backend) {
                tracing::warn!("not starting backend '{id}': {e}");
            }
        }

        let (shutdown, _) = watch::channel(false);
        let app = Arc::new(App { engine, manager, persist: persist.clone(), pictures, audio, scripts, changes, preview, shutdown });
        let router = api::router(app.clone(), Guard::new(&addr, &cfg.allowed_origins), opts.web_dir);

        let (stop_server, stopped) = oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let serve = axum::serve(listener, router).with_graceful_shutdown(async move {
                let _ = stopped.await;
            });
            if let Err(e) = serve.await {
                tracing::error!("server stopped: {e}");
            }
        });
        let saver = tokio::spawn(persist.run_saver());
        Ok(Daemon { app, addr, restore_on_exit: cfg.restore_on_exit && !opts.keep_lights, stop_server: Some(stop_server), server, saver })
    }

    /// Puts the devices back the way they were (unless told not to), stops accepting connections,
    /// closes WebSockets, stops the backends and the render thread, and writes the settings one
    /// last time. The devices come first: a console window being closed gives the program only a
    /// few seconds.
    pub async fn shutdown(mut self) {
        if self.restore_on_exit {
            let restored = self.app.manager.restore_all(Duration::from_secs(2)).await;
            if restored > 0 {
                tracing::info!("put {restored} device(s) back the way they were before OpenLumen");
            }
        }
        let _ = self.app.shutdown.send(true);
        if let Some(stop) = self.stop_server.take() {
            let _ = stop.send(());
        }
        if tokio::time::timeout(Duration::from_secs(3), &mut self.server).await.is_err() {
            self.server.abort();
        }
        self.app.manager.stop_all();
        self.app.audio.shutdown();
        let app = self.app.clone();
        let _ = tokio::task::spawn_blocking(move || app.engine.shutdown()).await;
        self.saver.abort();
        if let Err(e) = self.app.persist.flush() {
            tracing::warn!("could not save settings: {e:#}");
        }
    }
}
