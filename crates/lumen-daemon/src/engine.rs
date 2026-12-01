//! The render loop.
//!
//! It runs on its own OS thread so frame pacing never depends on how busy the async
//! runtime is (WebSocket clients, device I/O). The API talks to it through a command
//! channel and reads state from a snapshot channel; nothing is shared under a lock.
//!
//! Per frame: apply pending commands, adopt device changes, advance the effect,
//! sample every enabled device at its LED positions and hand the colours to the
//! [`Hub`]. While nobody watches the UI, that is all it does.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lumen_core::layout::{auto_place, grid_size};
use lumen_core::{
    effects, Assets, BlendMode, LayerPatch, LayerSpec, LedPoint, ParamSpec, ParamValue, Placement, Rgb, Scene, SceneDevice, SceneError,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, oneshot, watch};

use crate::audio::AudioManager;
use crate::config::{DeviceConfig, EffectConfig, LayerConfig};
use crate::hub::{ControllerRef, DeviceInfo, Hub};
use crate::persist::Persist;
use crate::preview;

/// The UI preview is a quarter-resolution canvas at this rate.
const PREVIEW_INTERVAL: Duration = Duration::from_millis(50);
const PREVIEW_FACTOR: usize = 4;

#[derive(Debug, Clone, PartialEq)]
pub enum CommandError {
    NotFound(String),
    Invalid(String),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(m) | Self::Invalid(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for CommandError {}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevicePatch {
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub scale: Option<f32>,
    pub enabled: Option<bool>,
    pub brightness: Option<f32>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    pub brightness: Option<f32>,
    pub gamma: Option<f32>,
    pub fps: Option<u32>,
}

#[derive(Debug, Clone)]
pub enum Command {
    /// Switches a layer to an effect (with these settings, the rest default). `layer: None` is the
    /// bottom layer, which is what a single-effect scene always meant.
    SetEffect {
        id: String,
        params: BTreeMap<String, ParamValue>,
        layer: Option<u32>,
    },
    SetParams {
        params: BTreeMap<String, ParamValue>,
        layer: Option<u32>,
    },
    /// Adds a layer on top, showing `effect` with its default settings.
    AddLayer {
        effect: String,
    },
    PatchLayer {
        id: u32,
        patch: LayerPatch,
    },
    RemoveLayer(u32),
    /// Moves a layer to a place in the stack (0 is the bottom).
    MoveLayer {
        id: u32,
        to: usize,
    },
    /// Replaces the whole stack (applying a saved look).
    SetLayers(Vec<LayerConfig>),
    SetSettings(SettingsPatch),
    PatchDevice {
        id: String,
        patch: DevicePatch,
    },
    ResetLayout,
    /// Puts devices where a saved layout says. Devices the layout does not know are packed into free spots.
    ApplyLayout(BTreeMap<String, DeviceConfig>),
}

struct Request {
    cmd: Command,
    reply: oneshot::Sender<Result<(), CommandError>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct EffectState {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Whether it follows the sound playing on the computer.
    pub audio: bool,
    pub specs: Vec<ParamSpec>,
    pub values: BTreeMap<String, ParamValue>,
}

/// One layer as the UI sees it.
#[derive(Clone, Debug, Serialize)]
pub struct LayerState {
    pub id: u32,
    pub name: String,
    pub enabled: bool,
    pub blend: BlendMode,
    pub opacity: f32,
    /// Empty means every device.
    pub targets: Vec<String>,
    pub effect: EffectState,
}

#[derive(Clone, Debug, Serialize)]
pub struct GridSize {
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, Serialize)]
pub struct DeviceState {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub kind: String,
    pub backend: String,
    /// The device this one belongs to, when it can be split into parts.
    pub controller: Option<ControllerRef>,
    pub leds: Vec<LedPoint>,
    pub grid: GridSize,
    pub placement: Placement,
    pub enabled: bool,
    pub brightness: f32,
}

#[derive(Clone, Debug, Serialize)]
pub struct CanvasSize {
    pub width: usize,
    pub height: usize,
}

/// Everything the UI needs to draw itself, minus per-frame colours.
#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub version: u64,
    /// The bottom layer's effect: what a scene with one layer always showed here.
    pub effect: EffectState,
    /// All the layers, bottom first.
    pub layers: Vec<LayerState>,
    pub brightness: f32,
    pub gamma: f32,
    pub fps: u32,
    pub canvas: CanvasSize,
    pub devices: Vec<DeviceState>,
}

pub struct Engine {
    scene: Scene,
    /// Listens to the sound playing on the computer while a shown layer follows it.
    audio: Arc<AudioManager>,
    hub: Arc<Hub>,
    persist: Arc<Persist>,
    /// Remembered placement for every device ever seen, including ones now unplugged.
    layouts: BTreeMap<String, DeviceConfig>,
    /// The hub description each scene device was built from.
    meta: BTreeMap<String, Arc<DeviceInfo>>,
    fps: u32,
    version: u64,
    snapshot_tx: watch::Sender<Arc<Snapshot>>,
    changes: broadcast::Sender<()>,
    preview_tx: broadcast::Sender<Arc<Vec<u8>>>,
    hub_events: broadcast::Receiver<()>,
    last_preview: Instant,
    /// All-black colours, sent to devices that are switched off.
    dark: Vec<Rgb>,
    stats: StatsWindow,
}

struct StatsWindow {
    since: Instant,
    frames: u32,
    busy: Duration,
    current: preview::Stats,
}

impl StatsWindow {
    fn new() -> Self {
        Self { since: Instant::now(), frames: 0, busy: Duration::ZERO, current: preview::Stats::default() }
    }

    fn record(&mut self, busy: Duration) {
        self.frames += 1;
        self.busy += busy;
        let elapsed = self.since.elapsed();
        if elapsed >= Duration::from_secs(1) {
            self.current = preview::Stats {
                fps_x10: (self.frames as f64 * 10.0 / elapsed.as_secs_f64()).round().min(u16::MAX as f64) as u16,
                frame_us: (self.busy.as_micros() / self.frames as u128).min(u32::MAX as u128) as u32,
            };
            *self = Self { current: self.current, ..Self::new() };
        }
    }
}

fn check_param(specs: &[ParamSpec], key: &str, value: &ParamValue) -> Result<ParamValue, CommandError> {
    let spec = specs.iter().find(|s| s.property == key).ok_or_else(|| CommandError::Invalid(format!("unknown parameter '{key}'")))?;
    spec.sanitize(value).ok_or_else(|| CommandError::Invalid(format!("invalid value for '{key}'")))
}

fn scene_error(e: SceneError) -> CommandError {
    match e {
        SceneError::NoSuchLayer(_) | SceneError::UnknownEffect(_) => CommandError::NotFound(e.to_string()),
        other => CommandError::Invalid(other.to_string()),
    }
}

/// What a saved layer becomes in the scene.
fn spec_of(layer: &LayerConfig) -> LayerSpec {
    LayerSpec {
        name: layer.name.clone(),
        enabled: layer.enabled,
        effect: layer.effect.id.clone(),
        params: layer.effect.params.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        blend: layer.blend,
        opacity: layer.opacity,
        targets: layer.targets.clone(),
    }
}

fn effect_state(layer: &lumen_core::Layer) -> EffectState {
    let def = layer.effect();
    EffectState {
        id: def.id,
        name: def.name,
        description: def.description,
        audio: layer.follows_sound(),
        specs: layer.params().specs().to_vec(),
        values: layer.params().values().clone(),
    }
}

fn finite(name: &str, v: f32) -> Result<f32, CommandError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CommandError::Invalid(format!("'{name}' must be a finite number")))
    }
}

impl Engine {
    pub fn new(
        hub: Arc<Hub>,
        persist: Arc<Persist>,
        changes: broadcast::Sender<()>,
        preview_tx: broadcast::Sender<Arc<Vec<u8>>>,
        assets: Assets,
        audio: Arc<AudioManager>,
    ) -> Self {
        let cfg = persist.get();
        let mut scene = Scene::with_assets(assets);
        // The layers in the settings, or (a file from before layers) the one effect. A layer whose
        // effect no longer exists is left out; if none is left, the scene keeps its default.
        let saved = if cfg.layers.is_empty() { vec![LayerConfig::from_effect(cfg.effect.clone())] } else { cfg.layers.clone() };
        let usable: Vec<LayerSpec> = saved
            .iter()
            .filter(|l| {
                let known = effects::find(&l.effect.id).is_some();
                if !known {
                    tracing::warn!("saved effect '{}' is not available; leaving that layer out", l.effect.id);
                }
                known
            })
            .map(spec_of)
            .collect();
        if usable.is_empty() {
            tracing::warn!("no saved effect is available; using the default");
        } else {
            match scene.set_layers(usable) {
                Ok(ignored) => ignored.iter().for_each(|w| tracing::warn!("ignoring a saved setting: {w}")),
                Err(e) => tracing::warn!("could not use the saved layers ({e}); using the default"),
            }
        }
        scene.set_brightness(cfg.brightness);
        scene.set_gamma(cfg.gamma);

        let hub_events = hub.subscribe();
        let placeholder = Arc::new(Snapshot {
            version: 0,
            effect: EffectState { id: "", name: "", description: "", audio: false, specs: Vec::new(), values: BTreeMap::new() },
            layers: Vec::new(),
            brightness: 1.0,
            gamma: 1.0,
            fps: cfg.fps,
            canvas: CanvasSize { width: 0, height: 0 },
            devices: Vec::new(),
        });
        let (snapshot_tx, _) = watch::channel(placeholder);
        let mut engine = Self {
            scene,
            audio,
            hub,
            persist,
            layouts: cfg.devices,
            meta: BTreeMap::new(),
            fps: cfg.fps,
            version: 0,
            snapshot_tx,
            changes,
            preview_tx,
            hub_events,
            last_preview: Instant::now(),
            dark: Vec::new(),
            stats: StatsWindow::new(),
        };
        engine.sync_devices();
        engine.publish();
        engine
    }

    pub fn subscribe_snapshots(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.snapshot_tx.subscribe()
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    // ---- commands -------------------------------------------------------------------

    /// Applies one command. Everything is validated before anything is changed, so a
    /// rejected command leaves the scene exactly as it was.
    pub fn apply(&mut self, cmd: Command) -> Result<(), CommandError> {
        match cmd {
            Command::SetEffect { id, params, layer } => {
                let layer = self.layer_or_base(layer)?;
                let def = effects::find(&id).ok_or_else(|| CommandError::NotFound(format!("unknown effect '{id}'")))?;
                let specs = (def.specs)();
                let checked =
                    params.iter().map(|(k, v)| check_param(&specs, k, v).map(|v| (k.clone(), v))).collect::<Result<Vec<_>, _>>()?;
                self.scene.set_layer_effect(layer, &id).map_err(scene_error)?;
                for (key, value) in checked {
                    self.scene.set_layer_param(layer, &key, &value).map_err(scene_error)?;
                }
            }
            Command::SetParams { params, layer } => {
                let layer = self.layer_or_base(layer)?;
                let specs = self
                    .scene
                    .layer(layer)
                    .ok_or_else(|| CommandError::NotFound(format!("there is no layer {layer}")))?
                    .params()
                    .specs()
                    .to_vec();
                let checked =
                    params.iter().map(|(k, v)| check_param(&specs, k, v).map(|v| (k.clone(), v))).collect::<Result<Vec<_>, _>>()?;
                for (key, value) in checked {
                    self.scene.set_layer_param(layer, &key, &value).map_err(scene_error)?;
                }
            }
            Command::AddLayer { effect } => {
                self.scene.add_layer(&effect).map_err(scene_error)?;
            }
            Command::PatchLayer { id, patch } => self.scene.patch_layer(id, patch).map_err(scene_error)?,
            Command::RemoveLayer(id) => self.scene.remove_layer(id).map_err(scene_error)?,
            Command::MoveLayer { id, to } => self.scene.move_layer(id, to).map_err(scene_error)?,
            Command::SetLayers(layers) => {
                let mut layers = layers;
                crate::config::tidy_layers(&mut layers);
                let ignored = self.scene.set_layers(layers.iter().map(spec_of).collect()).map_err(scene_error)?;
                ignored.iter().for_each(|w| tracing::warn!("ignoring a setting of the look: {w}"));
            }
            Command::SetSettings(p) => {
                let brightness = p.brightness.map(|v| finite("brightness", v)).transpose()?;
                let gamma = p.gamma.map(|v| finite("gamma", v)).transpose()?;
                if let Some(fps) = p.fps {
                    if !(5..=240).contains(&fps) {
                        return Err(CommandError::Invalid("'fps' must be between 5 and 240".into()));
                    }
                    self.fps = fps;
                }
                if let Some(b) = brightness {
                    self.scene.set_brightness(b);
                }
                if let Some(g) = gamma {
                    self.scene.set_gamma(g);
                }
            }
            Command::PatchDevice { id, patch } => {
                let x = patch.x.map(|v| finite("x", v)).transpose()?;
                let y = patch.y.map(|v| finite("y", v)).transpose()?;
                let scale = patch.scale.map(|v| finite("scale", v)).transpose()?;
                let brightness = patch.brightness.map(|v| finite("brightness", v)).transpose()?;
                let dev = self.scene.device_mut(&id).ok_or_else(|| CommandError::NotFound(format!("unknown device '{id}'")))?;
                dev.placement = Placement {
                    x: x.unwrap_or(dev.placement.x),
                    y: y.unwrap_or(dev.placement.y),
                    scale: scale.unwrap_or(dev.placement.scale),
                }
                .clamped();
                if let Some(enabled) = patch.enabled {
                    dev.enabled = enabled;
                }
                if let Some(b) = brightness {
                    dev.brightness = b.clamp(0.0, 1.0);
                }
                let cfg = DeviceConfig {
                    x: dev.placement.x,
                    y: dev.placement.y,
                    scale: dev.placement.scale,
                    enabled: dev.enabled,
                    brightness: dev.brightness,
                };
                self.layouts.insert(id, cfg);
            }
            Command::ApplyLayout(saved) => {
                let ok = |v: f32| v.is_finite();
                if saved.values().any(|c| !(ok(c.x) && ok(c.y) && ok(c.scale) && ok(c.brightness))) {
                    return Err(CommandError::Invalid("the layout holds a value that is not a number".into()));
                }
                self.layouts = saved;
                let ids: Vec<String> = self.scene.devices().iter().map(|d| d.id.clone()).collect();
                let canvas = self.scene.canvas_size();
                // The devices the layout knows first, so the others can be packed around them.
                let mut taken: Vec<(f32, f32, f32, f32)> = Vec::new();
                for id in &ids {
                    let (Some(cfg), Some(dev)) = (self.layouts.get(id), self.scene.device_mut(id)) else { continue };
                    dev.placement = Placement { x: cfg.x, y: cfg.y, scale: cfg.scale }.clamped();
                    dev.enabled = cfg.enabled;
                    dev.brightness = cfg.brightness.clamp(0.0, 1.0);
                    let grid = grid_size(&dev.leds);
                    taken.push((dev.placement.x, dev.placement.y, grid.0 * dev.placement.scale, grid.1 * dev.placement.scale));
                }
                for id in &ids {
                    if self.layouts.contains_key(id) {
                        continue;
                    }
                    let Some(dev) = self.scene.device_mut(id) else { continue };
                    let grid = grid_size(&dev.leds);
                    let placement = auto_place(&taken, grid, canvas);
                    taken.push((placement.x, placement.y, grid.0 * placement.scale, grid.1 * placement.scale));
                    dev.placement = placement;
                    let cfg = DeviceConfig {
                        x: placement.x,
                        y: placement.y,
                        scale: placement.scale,
                        enabled: dev.enabled,
                        brightness: dev.brightness,
                    };
                    self.layouts.insert(id.clone(), cfg);
                }
            }
            Command::ResetLayout => {
                let ids: Vec<String> = self.scene.devices().iter().map(|d| d.id.clone()).collect();
                let canvas = self.scene.canvas_size();
                let mut taken: Vec<(f32, f32, f32, f32)> = Vec::new();
                for id in ids {
                    let Some(dev) = self.scene.device_mut(&id) else { continue };
                    let grid = grid_size(&dev.leds);
                    let placement = auto_place(&taken, grid, canvas);
                    taken.push((placement.x, placement.y, grid.0 * placement.scale, grid.1 * placement.scale));
                    dev.placement = placement;
                    let cfg = DeviceConfig {
                        x: placement.x,
                        y: placement.y,
                        scale: placement.scale,
                        enabled: dev.enabled,
                        brightness: dev.brightness,
                    };
                    self.layouts.insert(id, cfg);
                }
            }
        }
        self.persist_state();
        self.publish();
        Ok(())
    }

    /// The layer a command is about: the one named, or the bottom one.
    fn layer_or_base(&self, layer: Option<u32>) -> Result<u32, CommandError> {
        match layer {
            Some(id) if self.scene.layer(id).is_some() => Ok(id),
            Some(id) => Err(CommandError::NotFound(format!("there is no layer {id}"))),
            None => Ok(self.scene.layers()[0].id()),
        }
    }

    fn persist_state(&self) {
        let effect = EffectConfig { id: self.scene.effect().id.into(), params: self.scene.params().values().clone() };
        let layers: Vec<LayerConfig> = self
            .scene
            .layers()
            .iter()
            .map(|l| LayerConfig {
                name: l.name.clone(),
                enabled: l.enabled,
                effect: EffectConfig { id: l.effect().id.into(), params: l.params().values().clone() },
                blend: l.blend,
                opacity: l.opacity,
                targets: l.targets.clone(),
            })
            .collect();
        let (brightness, gamma, fps) = (self.scene.brightness(), self.scene.gamma(), self.fps);
        let layouts = self.layouts.clone();
        self.persist.update(move |c| {
            c.effect = effect;
            c.layers = layers;
            c.brightness = brightness;
            c.gamma = gamma;
            c.fps = fps;
            c.devices = layouts;
        });
    }

    // ---- devices --------------------------------------------------------------------

    /// Adopts additions, removals and layout changes reported by the backends.
    /// Returns true when the scene changed.
    pub fn sync_devices(&mut self) -> bool {
        let infos = self.hub.list();
        let mut changed = false;
        let mut new_layouts = false;

        for info in &infos {
            let up_to_date = self.meta.get(&info.id).is_some_and(|m| **m == **info) && self.scene.device(&info.id).is_some();
            if up_to_date {
                continue;
            }
            let dev = match self.layouts.get(&info.id) {
                Some(saved) => SceneDevice {
                    id: info.id.clone(),
                    leds: info.leds.clone(),
                    placement: Placement { x: saved.x, y: saved.y, scale: saved.scale }.clamped(),
                    enabled: saved.enabled,
                    brightness: saved.brightness.clamp(0.0, 1.0),
                },
                None => {
                    let placement = auto_place(&self.scene.occupied_rects(), grid_size(&info.leds), self.scene.canvas_size());
                    self.layouts.insert(
                        info.id.clone(),
                        DeviceConfig { x: placement.x, y: placement.y, scale: placement.scale, enabled: true, brightness: 1.0 },
                    );
                    new_layouts = true;
                    SceneDevice { id: info.id.clone(), leds: info.leds.clone(), placement, enabled: true, brightness: 1.0 }
                }
            };
            self.scene.upsert_device(dev);
            self.meta.insert(info.id.clone(), info.clone());
            changed = true;
        }

        let alive: HashSet<&str> = infos.iter().map(|i| i.id.as_str()).collect();
        let before = self.scene.devices().len();
        self.scene.retain_devices(|id| alive.contains(id));
        self.meta.retain(|id, _| alive.contains(id.as_str()));
        changed |= before != self.scene.devices().len();

        if new_layouts {
            self.persist_state();
        }
        changed
    }

    fn hub_changed(&mut self) -> bool {
        let mut any = false;
        loop {
            match self.hub_events.try_recv() {
                Ok(()) => any = true,
                Err(broadcast::error::TryRecvError::Lagged(_)) => any = true,
                Err(_) => return any,
            }
        }
    }

    // ---- state ----------------------------------------------------------------------

    pub fn snapshot(&self) -> Snapshot {
        let (cw, ch) = self.scene.canvas_size();
        let devices = self
            .scene
            .devices()
            .iter()
            .filter_map(|d| {
                let info = self.meta.get(&d.id)?;
                let (w, h) = grid_size(&d.leds);
                Some(DeviceState {
                    id: d.id.clone(),
                    name: info.name.clone(),
                    vendor: info.vendor.clone(),
                    kind: info.kind.clone(),
                    backend: info.backend.clone(),
                    controller: info.controller.clone(),
                    leds: d.leds.clone(),
                    grid: GridSize { w, h },
                    placement: d.placement,
                    enabled: d.enabled,
                    brightness: d.brightness,
                })
            })
            .collect();
        Snapshot {
            version: self.version,
            effect: effect_state(&self.scene.layers()[0]),
            layers: self
                .scene
                .layers()
                .iter()
                .map(|l| LayerState {
                    id: l.id(),
                    name: l.name.clone(),
                    enabled: l.enabled,
                    blend: l.blend,
                    opacity: l.opacity,
                    targets: l.targets.clone(),
                    effect: effect_state(l),
                })
                .collect(),
            brightness: self.scene.brightness(),
            gamma: self.scene.gamma(),
            fps: self.fps,
            canvas: CanvasSize { width: cw, height: ch },
            devices,
        }
    }

    fn publish(&mut self) {
        self.version += 1;
        self.snapshot_tx.send_replace(Arc::new(self.snapshot()));
        let _ = self.changes.send(());
    }

    // ---- frames ---------------------------------------------------------------------

    /// Runs one frame. `t` is seconds since the engine started, `dt` since the last frame.
    pub fn frame(&mut self, t: f32, dt: f32) {
        let began = Instant::now();
        if self.hub_changed() && self.sync_devices() {
            self.publish();
        }

        // Listen to the sound playing on the computer only while a shown layer follows it.
        self.audio.set_wanted(self.scene.uses_audio());
        // A script that was edited can declare other settings, and a script that fails (or is fixed)
        // changes what the UI shows: tell it.
        if self.scene.update(t, dt) {
            self.publish();
        }

        let watching = self.preview_tx.receiver_count() > 0;
        let preview_due = watching && self.last_preview.elapsed() >= PREVIEW_INTERVAL;
        let mut leds: Vec<(String, Vec<Rgb>)> = Vec::new();
        {
            let hub = &self.hub;
            self.scene.sample_all(|id, colors| {
                hub.push(id, colors);
                if preview_due {
                    leds.push((id.to_string(), colors.to_vec()));
                }
            });
        }

        // A device that is switched off goes dark: it is sent black. The hub drops repeats, so
        // this is one packet when the device is switched off and nothing afterwards.
        for dev in self.scene.devices().iter().filter(|d| !d.enabled) {
            if self.dark.len() < dev.leds.len() {
                self.dark.resize(dev.leds.len(), Rgb::BLACK);
            }
            self.hub.push(&dev.id, &self.dark[..dev.leds.len()]);
        }

        if preview_due {
            self.last_preview = Instant::now();
            let (w, h, px) = self.scene.preview(PREVIEW_FACTOR);
            let bytes = preview::encode(&preview::Frame { stats: self.stats.current, canvas: (w, h, &px), devices: &leds });
            let _ = self.preview_tx.send(Arc::new(bytes));
        }
        self.stats.record(began.elapsed());
    }

    /// The thread body: wait for the next frame deadline (handling commands as they
    /// arrive), run a frame, repeat. A late frame is skipped over, not caught up.
    fn run(mut self, commands: mpsc::Receiver<Request>, stop: Arc<AtomicBool>) {
        let start = Instant::now();
        let mut last = start;
        let mut deadline = start;
        loop {
            loop {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match commands.recv_timeout(deadline - now) {
                    Ok(req) => {
                        let result = self.apply(req.cmd);
                        let _ = req.reply.send(result);
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let now = Instant::now();
            let dt = now.duration_since(last).as_secs_f32();
            last = now;
            self.frame(now.duration_since(start).as_secs_f32(), dt);

            deadline += Duration::from_secs_f64(1.0 / self.fps.max(1) as f64);
            let after = Instant::now();
            if deadline < after {
                deadline = after;
            }
        }
    }
}

/// Handle to the running engine thread.
pub struct EngineHandle {
    commands: mpsc::Sender<Request>,
    snapshot: watch::Receiver<Arc<Snapshot>>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl EngineHandle {
    pub async fn send(&self, cmd: Command) -> Result<(), CommandError> {
        let (reply, rx) = oneshot::channel();
        let stopped = || CommandError::Invalid("the engine has stopped".into());
        self.commands.send(Request { cmd, reply }).map_err(|_| stopped())?;
        rx.await.map_err(|_| stopped())?
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.snapshot.borrow().clone()
    }

    /// Stops the thread and waits for it (at most one frame period).
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = thread.join();
        }
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn start(
    hub: Arc<Hub>,
    persist: Arc<Persist>,
    changes: broadcast::Sender<()>,
    preview_tx: broadcast::Sender<Arc<Vec<u8>>>,
    assets: Assets,
    audio: Arc<AudioManager>,
) -> std::io::Result<EngineHandle> {
    let engine = Engine::new(hub, persist, changes, preview_tx, assets, audio);
    let snapshot = engine.subscribe_snapshots();
    let (commands, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let thread = std::thread::Builder::new().name("lumen-engine".into()).spawn(move || engine.run(rx, thread_stop))?;
    Ok(EngineHandle { commands, snapshot, stop, thread: Mutex::new(Some(thread)) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use tokio::sync::Notify;

    fn test_audio() -> Arc<AudioManager> {
        AudioManager::new(crate::audio::AudioSource::Demo, broadcast::channel(4).0)
    }

    struct Rig {
        engine: Engine,
        hub: Arc<Hub>,
        persist: Arc<Persist>,
        preview: broadcast::Sender<Arc<Vec<u8>>>,
        changes: broadcast::Receiver<()>,
    }

    fn rig_with(cfg: Config) -> Rig {
        let hub = Arc::new(Hub::new());
        let persist = Persist::new(None, cfg);
        let (changes_tx, changes) = broadcast::channel(64);
        let (preview, _) = broadcast::channel(4);
        let engine = Engine::new(hub.clone(), persist.clone(), changes_tx, preview.clone(), Assets::default(), test_audio());
        Rig { engine, hub, persist, preview, changes }
    }

    fn rig() -> Rig {
        rig_with(Config::default())
    }

    fn device(id: &str, n: usize) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: format!("Device {id}"),
            vendor: "ACME".into(),
            kind: "ledstrip".into(),
            backend: "test".into(),
            leds: (0..n).map(|i| LedPoint { x: i as f32, y: 0.0 }).collect(),
            controller: None,
        }
    }

    fn plug(rig: &Rig, id: &str, n: usize) -> watch::Receiver<Arc<Vec<Rgb>>> {
        rig.hub.add(device(id, n), Arc::new(Notify::new()))
    }

    fn solid(color: &str) -> Command {
        Command::SetEffect { id: "solid".into(), params: [("color".to_string(), ParamValue::Text(color.into()))].into(), layer: None }
    }

    #[test]
    fn devices_are_placed_without_overlap_and_frames_reach_the_hub() {
        let mut r = rig();
        let _a = plug(&r, "a", 20);
        let _b = plug(&r, "b", 20);
        r.engine.frame(0.0, 0.016);
        let snap = r.engine.snapshot();
        assert_eq!(snap.devices.len(), 2);
        let (pa, pb) = (snap.devices[0].placement, snap.devices[1].placement);
        assert!((pa.x, pa.y) != (pb.x, pb.y), "both devices landed on the same spot: {pa:?} {pb:?}");
        r.engine.apply(solid("#102030")).unwrap();
        r.engine.frame(0.1, 0.016);
        assert_eq!(*r.hub.latest("a").unwrap(), vec![Rgb::new(0x10, 0x20, 0x30); 20]);
        assert_eq!(*r.hub.latest("b").unwrap(), vec![Rgb::new(0x10, 0x20, 0x30); 20]);
    }

    #[test]
    fn placements_are_remembered_across_unplug_and_restart() {
        let mut r = rig();
        let _a = plug(&r, "a", 10);
        r.engine.frame(0.0, 0.016);
        r.engine
            .apply(Command::PatchDevice {
                id: "a".into(),
                patch: DevicePatch { x: Some(100.0), y: Some(50.0), scale: Some(7.0), enabled: Some(false), brightness: Some(0.5) },
            })
            .unwrap();

        // Unplug and replug: same id comes back with its old placement.
        r.hub.remove_device("a");
        r.engine.frame(0.1, 0.016);
        assert!(r.engine.snapshot().devices.is_empty());
        let _a = plug(&r, "a", 10);
        r.engine.frame(0.2, 0.016);
        let d = r.engine.snapshot().devices.remove(0);
        assert_eq!((d.placement.x, d.placement.y, d.placement.scale), (100.0, 50.0, 7.0));
        assert!(!d.enabled);
        assert_eq!(d.brightness, 0.5);

        // And a brand-new engine built from the saved settings restores them too.
        let saved = r.persist.get();
        assert_eq!(saved.devices["a"].scale, 7.0);
        let mut r2 = rig_with(saved);
        let _a2 = plug(&r2, "a", 10);
        r2.engine.frame(0.0, 0.016);
        let d2 = r2.engine.snapshot().devices.remove(0);
        assert_eq!((d2.placement.x, d2.placement.scale, d2.enabled), (100.0, 7.0, false));
    }

    #[test]
    fn invalid_commands_change_nothing() {
        let mut r = rig();
        r.engine.apply(solid("#102030")).unwrap();
        let before = r.engine.snapshot();

        let bad_param = r.engine.apply(Command::SetParams { params: [("nope".to_string(), ParamValue::Number(1.0))].into(), layer: None });
        assert!(matches!(bad_param, Err(CommandError::Invalid(_))));
        let bad_value = r
            .engine
            .apply(Command::SetParams { params: [("color".to_string(), ParamValue::Text("not a colour".into()))].into(), layer: None });
        assert!(matches!(bad_value, Err(CommandError::Invalid(_))));
        let unknown_effect = r.engine.apply(Command::SetEffect { id: "nope".into(), params: BTreeMap::new(), layer: None });
        assert!(matches!(unknown_effect, Err(CommandError::NotFound(_))));
        // A bad parameter must not even switch the effect.
        let mixed = r.engine.apply(Command::SetEffect {
            id: "plasma".into(),
            params: [("speed".to_string(), ParamValue::Text("fast".into()))].into(),
            layer: None,
        });
        assert!(matches!(mixed, Err(CommandError::Invalid(_))));
        assert!(r.engine.apply(Command::SetSettings(SettingsPatch { fps: Some(1), ..Default::default() })).is_err());
        let nan = SettingsPatch { brightness: Some(f32::NAN), fps: Some(30), ..Default::default() };
        assert!(r.engine.apply(Command::SetSettings(nan)).is_err());
        let missing = r.engine.apply(Command::PatchDevice { id: "ghost".into(), patch: DevicePatch::default() });
        assert!(matches!(missing, Err(CommandError::NotFound(_))));

        let after = r.engine.snapshot();
        assert_eq!(after.version, before.version, "rejected commands must not publish");
        assert_eq!(after.effect.id, "solid");
        assert_eq!(after.fps, before.fps, "the fps of a rejected settings patch must not leak through");
    }

    #[test]
    fn settings_effects_and_params_apply_and_persist() {
        let mut r = rig();
        r.engine
            .apply(Command::SetEffect { id: "plasma".into(), params: [("speed".to_string(), ParamValue::Number(9.0))].into(), layer: None })
            .unwrap();
        r.engine.apply(Command::SetSettings(SettingsPatch { brightness: Some(0.4), gamma: Some(2.2), fps: Some(30) })).unwrap();
        let snap = r.engine.snapshot();
        assert_eq!((snap.effect.id, snap.fps), ("plasma", 30));
        assert_eq!(snap.effect.values["speed"], ParamValue::Number(9.0));
        assert!((snap.brightness - 0.4).abs() < 1e-6 && (snap.gamma - 2.2).abs() < 1e-6);
        let saved = r.persist.get();
        assert_eq!(saved.effect.id, "plasma");
        assert_eq!(saved.effect.params["speed"], ParamValue::Number(9.0));
        assert_eq!((saved.fps, saved.gamma), (30, 2.2));
    }

    #[test]
    fn a_saved_effect_is_restored_and_a_broken_one_is_survivable() {
        let effect = EffectConfig { id: "breathing".into(), params: [("speed".to_string(), ParamValue::Number(7.0))].into() };
        let r = rig_with(Config { effect, brightness: 0.3, ..Config::default() });
        let snap = r.engine.snapshot();
        assert_eq!(snap.effect.id, "breathing");
        assert_eq!(snap.effect.values["speed"], ParamValue::Number(7.0));
        assert!((snap.brightness - 0.3).abs() < 1e-6);

        let effect = EffectConfig { id: "removed_effect".into(), params: [("zzz".to_string(), ParamValue::Number(1.0))].into() };
        let r = rig_with(Config { effect, ..Config::default() });
        assert_eq!(r.engine.snapshot().effect.id, lumen_core::scene::DEFAULT_EFFECT);
    }

    #[test]
    fn a_device_that_is_switched_off_goes_dark_once_and_then_stays_quiet() {
        let mut r = rig();
        let mut a = plug(&r, "a", 4);
        r.engine.apply(solid("#ff0000")).unwrap();
        r.engine.frame(0.0, 0.016);
        assert_eq!(r.hub.latest("a").unwrap()[0], Rgb::new(255, 0, 0));
        a.borrow_and_update();

        r.engine.apply(Command::PatchDevice { id: "a".into(), patch: DevicePatch { enabled: Some(false), ..Default::default() } }).unwrap();
        r.engine.frame(0.1, 0.016);
        assert_eq!(*r.hub.latest("a").unwrap(), vec![Rgb::BLACK; 4], "switching a device off turns its lights off");
        assert!(a.has_changed().unwrap(), "the black frame has to reach the backend");
        a.borrow_and_update();

        // Whatever the effect does afterwards, the device is not woken again.
        r.engine.apply(solid("#00ff00")).unwrap();
        r.engine.frame(0.2, 0.016);
        r.engine.frame(0.3, 0.016);
        assert!(!a.has_changed().unwrap());

        // Switching it back on resumes the effect.
        r.engine.apply(Command::PatchDevice { id: "a".into(), patch: DevicePatch { enabled: Some(true), ..Default::default() } }).unwrap();
        r.engine.frame(0.4, 0.016);
        assert_eq!(r.hub.latest("a").unwrap()[0], Rgb::new(0, 255, 0));
    }

    #[test]
    fn reset_layout_packs_devices_again() {
        let mut r = rig();
        let _a = plug(&r, "a", 18);
        let _b = plug(&r, "b", 18);
        r.engine.frame(0.0, 0.016);
        for id in ["a", "b"] {
            r.engine
                .apply(Command::PatchDevice { id: id.into(), patch: DevicePatch { x: Some(1.0), y: Some(1.0), ..Default::default() } })
                .unwrap();
        }
        r.engine.apply(Command::ResetLayout).unwrap();
        let snap = r.engine.snapshot();
        let (a, b) = (&snap.devices[0], &snap.devices[1]);
        let (pa, pb) = (a.placement, b.placement);
        let overlap = pa.x < pb.x + b.grid.w * pb.scale
            && pb.x < pa.x + a.grid.w * pa.scale
            && pa.y < pb.y + b.grid.h * pb.scale
            && pb.y < pa.y + a.grid.h * pa.scale;
        assert!(!overlap, "{pa:?} {pb:?}");
        assert_eq!(r.persist.get().devices["b"].x, pb.x);
    }

    #[test]
    fn the_snapshot_version_and_change_notifications_advance() {
        let mut r = rig();
        while r.changes.try_recv().is_ok() {}
        let v0 = r.engine.snapshot().version;
        r.engine.apply(solid("#000001")).unwrap();
        assert!(r.engine.snapshot().version > v0);
        assert!(r.changes.try_recv().is_ok());
        let _a = plug(&r, "a", 3);
        r.engine.frame(0.0, 0.016);
        assert_eq!(r.engine.snapshot().devices.len(), 1);
        assert!(r.changes.try_recv().is_ok(), "a new device must notify the UI");
    }

    #[test]
    fn preview_is_only_built_while_somebody_listens() {
        let mut r = rig();
        let _a = plug(&r, "a", 3);
        r.engine.last_preview = Instant::now() - Duration::from_secs(1);
        r.engine.frame(0.0, 0.016);
        // Nobody subscribed: nothing was built, so `last_preview` was not touched.
        assert!(r.engine.last_preview.elapsed() >= Duration::from_millis(900));

        let mut rx = r.preview.subscribe();
        r.engine.frame(0.1, 0.016);
        let bytes = rx.try_recv().expect("a preview frame is sent once somebody listens");
        let decoded = preview::decode(&bytes).expect("valid frame");
        assert_eq!((decoded.canvas_w, decoded.canvas_h), (80, 50));
        assert_eq!(decoded.devices.len(), 1);
        assert_eq!(decoded.devices[0].0, "a");
        assert_eq!(decoded.devices[0].1.len(), 3);

        // Rate limited: the very next frame does not send another one.
        r.engine.frame(0.11, 0.016);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_changed_device_description_is_adopted() {
        let mut r = rig();
        let _a = plug(&r, "a", 4);
        r.engine.frame(0.0, 0.016);
        assert_eq!(r.engine.snapshot().devices[0].leds.len(), 4);
        let _a = plug(&r, "a", 9); // same id, new layout
        r.engine.frame(0.1, 0.016);
        assert_eq!(r.engine.snapshot().devices[0].leds.len(), 9);
        assert_eq!(r.hub.latest("a").unwrap().len(), 9);
    }

    #[test]
    fn frames_are_cheap_even_with_many_leds() {
        let mut r = rig();
        let rxs: Vec<_> = (0..20).map(|i| plug(&r, &format!("d{i}"), 300)).collect();
        r.engine.apply(Command::SetEffect { id: "plasma".into(), params: BTreeMap::new(), layer: None }).unwrap();
        r.engine.frame(0.0, 0.016);
        let started = Instant::now();
        let frames = 200;
        for i in 0..frames {
            r.engine.frame(i as f32 * 0.016, 0.016);
        }
        let per_frame = started.elapsed() / frames;
        eprintln!("frame cost with 6000 LEDs of plasma: {per_frame:?}");
        // 6000 LEDs of plasma. Debug builds are 10-50x slower than release, so the bound is loose;
        // the release figure is reported in the project docs.
        assert!(per_frame < Duration::from_millis(40), "a frame took {per_frame:?}");
        drop(rxs);
    }

    #[tokio::test]
    async fn the_thread_applies_commands_and_runs_frames() {
        let hub = Arc::new(Hub::new());
        let persist = Persist::new(None, Config { fps: 60, ..Config::default() });
        let (changes, _keep) = broadcast::channel(16);
        let (preview_tx, _) = broadcast::channel(4);
        let handle = start(hub.clone(), persist, changes, preview_tx, Assets::default(), test_audio()).unwrap();
        let rx = hub.add(device("a", 5), Arc::new(Notify::new()));

        handle.send(solid("#0a0b0c")).await.unwrap();
        let err = handle.send(Command::SetEffect { id: "nope".into(), params: BTreeMap::new(), layer: None }).await;
        assert!(matches!(err, Err(CommandError::NotFound(_))));

        let mut ok = false;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if hub.latest("a").is_some_and(|f| f.first() == Some(&Rgb::new(0x0a, 0x0b, 0x0c))) {
                ok = true;
                break;
            }
        }
        assert!(ok, "the engine thread never delivered a frame");
        assert_eq!(handle.snapshot().effect.id, "solid");
        drop(rx);

        handle.shutdown();
        assert!(handle.send(solid("#000000")).await.is_err(), "commands after shutdown must fail, not hang");
    }

    #[tokio::test]
    async fn the_thread_keeps_its_frame_rate() {
        let hub = Arc::new(Hub::new());
        let persist = Persist::new(None, Config { fps: 50, ..Config::default() });
        let (changes, _keep) = broadcast::channel(16);
        let (preview_tx, _) = broadcast::channel(4);
        let handle = start(hub.clone(), persist, changes, preview_tx.clone(), Assets::default(), test_audio()).unwrap();
        let mut watcher = preview_tx.subscribe();
        // A rotating effect on a device guarantees changed frames; count preview frames
        // instead (20 per second by design) to prove the loop is alive and paced.
        let _rx = hub.add(device("a", 3), Arc::new(Notify::new()));
        let started = Instant::now();
        let mut got = 0;
        while started.elapsed() < Duration::from_millis(1100) {
            if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_millis(200), watcher.recv()).await {
                got += 1;
            }
        }
        handle.shutdown();
        assert!((12..=24).contains(&got), "expected ~20 preview frames per second, got {got}");
    }
}
