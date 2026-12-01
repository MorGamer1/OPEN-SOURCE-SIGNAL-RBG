//! REST + WebSocket API and static serving of the web UI.
//!
//! ```text
//! GET    /api/state             everything the UI draws (effect, devices, backends, settings)
//! GET    /api/effects           the effect catalogue with parameter specs
//! PUT    /api/effect            {"id": "plasma", "params": {...}}   switch effect (of layer ?layer=ID)
//! PATCH  /api/effect/params     {"speed": 5, "color": "#ff0000"}    change parameters (of layer ?layer=ID)
//! POST   /api/layers            {"effect": "solid"}                 add a layer on top
//! PATCH  /api/layers/{id}       {"name", "enabled", "blend", "opacity", "targets"}
//! DELETE /api/layers/{id}       remove a layer (the last one stays)
//! POST   /api/layers/{id}/move  {"to": 0}                           move to a place in the stack, 0 = bottom
//! PATCH  /api/settings          {"brightness", "gamma", "fps", "device_fps"}
//! PATCH  /api/devices/{id}      {"x", "y", "scale", "enabled", "brightness"}
//! PUT    /api/splits/{id}       {"parts": [{"name", "first", "count", "shape", "top", "reverse"}]}
//! POST   /api/locate/{id}       {"first", "count", "mode", "seconds"}  light a run of LEDs, the rest off
//! DELETE /api/locate/{id}       hand the device back to the effect
//! PUT    /api/presets/{name}    save the current look; POST .../apply, DELETE
//! PUT    /api/layouts/{name}    save the current arrangement; POST .../apply, DELETE
//! POST   /api/layout/reset      pack all devices onto the canvas again
//! GET    /api/scripts/{name}    the script's source; PUT {"source"} saves it and says what is wrong; DELETE
//! POST   /api/script-check      {"source"}   check a script without saving it
//! GET    /api/script-examples   the scripts that come with the program
//! PUT    /api/audio             {"source": "system" | "demo"}        what the sound effects listen to
//! PUT    /api/images/{name}     ?width&height&delays, body: raw RGB frames  keep a picture; DELETE removes it
//! GET    /api/backends          connection status of every backend
//! POST   /api/backends          {"kind": "openrgb", "host": "...", "port": 6742} or {"kind": "sim"}
//! DELETE /api/backends/{id}
//! GET    /ws                    state as JSON text, preview frames as binary (see `preview`)
//! ```
//!
//! Errors are `{"error": "message"}` with a matching status code.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{any, get, patch, post, put};
use axum::{middleware, Json, Router};
use lumen_core::effects::REGISTRY;
use lumen_core::{BlendMode, LayerPatch, ParamSpec, ParamValue};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;
use tower_http::services::ServeDir;

use crate::app::App;
use crate::audio::{AudioSource, AudioStatus};
use crate::backends::{BackendError, BackendStatus, LocateError, LocateSpec};
use crate::config::{
    clean_name, validate_parts, BackendConfig, EffectConfig, LayerConfig, LayoutConfig, PartConfig, PresetConfig, MAX_SAVED,
};
use crate::engine::{Command, CommandError, DevicePatch, SettingsPatch, Snapshot};
use crate::guard::{self, Guard};
use crate::pictures::PictureError;
use crate::scripts::{CheckReport, ScriptInfo, ScriptStoreError};
use lumen_core::images::{ImageError, ImageInfo, MAX_IMAGE_BYTES};

pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(serde_json::json!({ "error": self.message }))).into_response()
    }
}

impl From<CommandError> for ApiError {
    fn from(e: CommandError) -> Self {
        let status = match e {
            CommandError::NotFound(_) => StatusCode::NOT_FOUND,
            CommandError::Invalid(_) => StatusCode::BAD_REQUEST,
        };
        Self::new(status, e.to_string())
    }
}

impl From<BackendError> for ApiError {
    fn from(e: BackendError) -> Self {
        let status = match e {
            BackendError::Duplicate(_) => StatusCode::CONFLICT,
            BackendError::BadId(_) | BackendError::Invalid(_) => StatusCode::BAD_REQUEST,
        };
        Self::new(status, e.to_string())
    }
}

type ApiResult<T> = Result<T, ApiError>;

fn body<T>(parsed: Result<Json<T>, JsonRejection>) -> ApiResult<T> {
    parsed.map(|Json(v)| v).map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.body_text()))
}

// ---- state -----------------------------------------------------------------------------

#[derive(Serialize)]
struct Settings {
    device_fps: u32,
}

#[derive(Serialize)]
struct FullState<'a> {
    #[serde(flatten)]
    snapshot: &'a Snapshot,
    settings: Settings,
    backends: Vec<BackendStatus>,
    /// Devices split into parts, by the id of the device that is split.
    splits: BTreeMap<String, Vec<PartConfig>>,
    presets: Vec<PresetInfo>,
    layouts: Vec<LayoutInfo>,
    /// Pictures the picture effect can show.
    images: Vec<ImageInfo>,
    /// Listening to the sound playing on the computer.
    audio: AudioStatus,
    /// The scripts that were written, and what is wrong with them.
    scripts: Vec<ScriptInfo>,
}

#[derive(Serialize)]
struct PresetInfo {
    name: String,
    /// The id of the effect it uses.
    effect: String,
    /// How many layers the look has.
    layers: usize,
    brightness: f32,
    gamma: f32,
}

#[derive(Serialize)]
struct LayoutInfo {
    name: String,
    /// How many devices it positions, and how many parts it splits devices into.
    devices: usize,
    parts: usize,
}

/// The JSON the UI renders from. Sent over HTTP on demand and over the WebSocket on change.
pub fn state_json(app: &App) -> String {
    let snapshot = app.engine.snapshot();
    let full = FullState {
        images: app.pictures.library().list(),
        audio: app.audio.status(),
        scripts: app.scripts.list(),
        snapshot: &snapshot,
        settings: Settings { device_fps: app.persist.read(|c| c.device_fps) },
        backends: app.manager.statuses(),
        splits: app.persist.read(|c| c.splits.clone()),
        presets: app.persist.read(|c| {
            c.presets
                .iter()
                .map(|(name, p)| PresetInfo {
                    name: name.clone(),
                    effect: p.effect.id.clone(),
                    layers: p.layers.len().max(1),
                    brightness: p.brightness,
                    gamma: p.gamma,
                })
                .collect()
        }),
        layouts: app.persist.read(|c| {
            c.layouts
                .iter()
                .map(|(name, l)| LayoutInfo { name: name.clone(), devices: l.devices.len(), parts: l.splits.values().map(Vec::len).sum() })
                .collect()
        }),
    };
    serde_json::to_string(&full).expect("state serializes")
}

fn json_text(text: String) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], text).into_response()
}

async fn get_state(State(app): State<Arc<App>>) -> Response {
    json_text(state_json(&app))
}

#[derive(Serialize)]
struct EffectInfo {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    /// Whether it follows the sound playing on the computer.
    audio: bool,
    specs: Vec<ParamSpec>,
}

async fn list_effects() -> Json<Vec<EffectInfo>> {
    Json(
        REGISTRY
            .iter()
            .map(|d| EffectInfo { id: d.id, name: d.name, description: d.description, audio: d.audio, specs: (d.specs)() })
            .collect(),
    )
}

// ---- commands --------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetEffectBody {
    id: String,
    #[serde(default)]
    params: BTreeMap<String, ParamValue>,
}

/// `?layer=ID` says which layer an effect request is about. Left out, it is the bottom layer.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerQuery {
    layer: Option<u32>,
}

fn layer_of(query: Result<Query<LayerQuery>, QueryRejection>) -> ApiResult<Option<u32>> {
    query.map(|Query(q)| q.layer).map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.body_text()))
}

async fn set_effect(
    State(app): State<Arc<App>>,
    query: Result<Query<LayerQuery>, QueryRejection>,
    req: Result<Json<SetEffectBody>, JsonRejection>,
) -> ApiResult<StatusCode> {
    let layer = layer_of(query)?;
    let SetEffectBody { id, params } = body(req)?;
    app.engine.send(Command::SetEffect { id, params, layer }).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_params(
    State(app): State<Arc<App>>,
    query: Result<Query<LayerQuery>, QueryRejection>,
    req: Result<Json<BTreeMap<String, ParamValue>>, JsonRejection>,
) -> ApiResult<StatusCode> {
    let layer = layer_of(query)?;
    app.engine.send(Command::SetParams { params: body(req)?, layer }).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- layers ----------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddLayerBody {
    /// The effect the new layer shows. Left out: a solid colour.
    effect: Option<String>,
}

/// Adds a layer on top of the others. Answers `201` with `{"id": N}`, the new layer's id.
async fn add_layer(
    State(app): State<Arc<App>>,
    req: Result<Json<AddLayerBody>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let effect = body(req)?.effect.unwrap_or_else(|| "solid".to_string());
    app.engine.send(Command::AddLayer { effect }).await?;
    let id = app.engine.snapshot().layers.last().map(|l| l.id);
    Ok((StatusCode::CREATED, Json(serde_json::json!({ "id": id }))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerPatchBody {
    name: Option<String>,
    enabled: Option<bool>,
    blend: Option<BlendMode>,
    /// 0 to 1.
    opacity: Option<f32>,
    /// The devices (or parts) it is aimed at; an empty list means every device.
    targets: Option<Vec<String>>,
}

async fn patch_layer(
    State(app): State<Arc<App>>,
    Path(id): Path<u32>,
    req: Result<Json<LayerPatchBody>, JsonRejection>,
) -> ApiResult<StatusCode> {
    let LayerPatchBody { name, enabled, blend, opacity, targets } = body(req)?;
    app.engine.send(Command::PatchLayer { id, patch: LayerPatch { name, enabled, blend, opacity, targets } }).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_layer(State(app): State<Arc<App>>, Path(id): Path<u32>) -> ApiResult<StatusCode> {
    app.engine.send(Command::RemoveLayer(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveLayerBody {
    to: usize,
}

async fn move_layer(
    State(app): State<Arc<App>>,
    Path(id): Path<u32>,
    req: Result<Json<MoveLayerBody>, JsonRejection>,
) -> ApiResult<StatusCode> {
    app.engine.send(Command::MoveLayer { id, to: body(req)?.to }).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsBody {
    brightness: Option<f32>,
    gamma: Option<f32>,
    fps: Option<u32>,
    device_fps: Option<u32>,
}

async fn patch_settings(State(app): State<Arc<App>>, req: Result<Json<SettingsBody>, JsonRejection>) -> ApiResult<StatusCode> {
    let SettingsBody { brightness, gamma, fps, device_fps } = body(req)?;
    if let Some(d) = device_fps {
        if !(1..=120).contains(&d) {
            return Err(ApiError::new(StatusCode::BAD_REQUEST, "'device_fps' must be between 1 and 120"));
        }
    }
    if brightness.is_some() || gamma.is_some() || fps.is_some() {
        app.engine.send(Command::SetSettings(SettingsPatch { brightness, gamma, fps })).await?;
    }
    if let Some(d) = device_fps {
        app.manager.set_device_fps(d);
        app.persist.update(|c| c.device_fps = d);
        let _ = app.changes.send(());
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn patch_device(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    req: Result<Json<DevicePatch>, JsonRejection>,
) -> ApiResult<StatusCode> {
    app.engine.send(Command::PatchDevice { id, patch: body(req)? }).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SplitsBody {
    parts: Vec<PartConfig>,
}

/// Splits a device into parts, or (with an empty list) shows it as a whole again.
async fn put_splits(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    req: Result<Json<SplitsBody>, JsonRejection>,
) -> ApiResult<StatusCode> {
    let wanted = body(req)?.parts;
    let device = app
        .manager
        .controller(&id)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, format!("there is no device '{id}' that can be split")))?;
    let parts = validate_parts(&wanted, device.leds).map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e))?;
    app.persist.update(|c| {
        if parts.is_empty() {
            c.splits.remove(&id);
        } else {
            c.splits.insert(id.clone(), parts.clone());
        }
    });
    app.manager.set_splits(&id, parts);
    let _ = app.changes.send(());
    Ok(StatusCode::NO_CONTENT)
}

/// Lights a run of a device's LEDs and turns the rest of that device off for a few seconds, so a
/// person can see which physical thing those LEDs are. Sending it again moves or extends the
/// light. The numbers count LEDs of the whole device, from 0, whatever its parts are.
async fn post_locate(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    req: Result<Json<LocateSpec>, JsonRejection>,
) -> ApiResult<StatusCode> {
    let spec = body(req)?;
    locate(&app, &id, Some(spec))
}

async fn delete_locate(State(app): State<Arc<App>>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    locate(&app, &id, None)
}

fn locate(app: &App, id: &str, spec: Option<LocateSpec>) -> ApiResult<StatusCode> {
    match app.manager.locate(id, spec) {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(LocateError::Invalid(why)) => Err(ApiError::new(StatusCode::BAD_REQUEST, why)),
        Err(LocateError::Unknown) => {
            Err(ApiError::new(StatusCode::NOT_FOUND, format!("there is no connected device '{id}' to light; is OpenRGB connected?")))
        }
    }
}

// ---- scripts ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptBody {
    source: String,
}

fn script_error(e: ScriptStoreError) -> ApiError {
    use lumen_core::script::ScriptLibraryError as L;
    let status = match &e {
        ScriptStoreError::Library(L::BadName) => StatusCode::BAD_REQUEST,
        ScriptStoreError::Library(L::TooBig(_)) => StatusCode::PAYLOAD_TOO_LARGE,
        ScriptStoreError::Library(L::TooMany) => StatusCode::CONFLICT,
        ScriptStoreError::Disk(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError::new(status, e.to_string())
}

async fn get_script(State(app): State<Arc<App>>, Path(name): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let source = app.scripts.source(&name).ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, format!("there is no script '{name}'")))?;
    Ok(Json(serde_json::json!({ "name": name, "source": source })))
}

/// Saves a script and says what is wrong with it. A script that is wrong is still saved (so it can be
/// finished a little at a time) and the answer says where: `{"ok": false, "error": {"message", "line",
/// "column"}}`. A script that is running is replaced at once; if the new one does not compile, the old
/// one keeps running.
async fn put_script(
    State(app): State<Arc<App>>,
    Path(name): Path<String>,
    req: Result<Json<ScriptBody>, JsonRejection>,
) -> ApiResult<Json<CheckReport>> {
    let ScriptBody { source } = body(req)?;
    let store = app.scripts.clone();
    let report = tokio::task::spawn_blocking(move || store.put(&name, &source))
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    // Even if it could not be written to disk it may be in use now: tell the UI.
    let _ = app.changes.send(());
    Ok(Json(report.map_err(script_error)?))
}

async fn delete_script(State(app): State<Arc<App>>, Path(name): Path<String>) -> ApiResult<StatusCode> {
    let store = app.scripts.clone();
    let wanted = name.clone();
    let had = tokio::task::spawn_blocking(move || store.delete(&wanted))
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(script_error)?;
    let _ = app.changes.send(());
    if had {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::new(StatusCode::NOT_FOUND, format!("there is no script '{name}'")))
    }
}

/// Checks a script without saving it or running it: for showing mistakes while it is being typed.
async fn check_script(req: Result<Json<ScriptBody>, JsonRejection>) -> ApiResult<Json<CheckReport>> {
    let ScriptBody { source } = body(req)?;
    if source.len() > lumen_core::script::MAX_SOURCE_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("that script is {} bytes; the limit is {}", source.len(), lumen_core::script::MAX_SOURCE_BYTES),
        ));
    }
    Ok(Json(CheckReport::of(&source)))
}

#[derive(Serialize)]
struct ExampleInfo {
    name: &'static str,
    description: &'static str,
    source: &'static str,
}

async fn script_examples() -> Json<Vec<ExampleInfo>> {
    Json(lumen_core::script::EXAMPLES.iter().map(|e| ExampleInfo { name: e.name, description: e.description, source: e.source }).collect())
}

// ---- sound -----------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AudioBody {
    source: AudioSource,
}

/// Chooses what the sound effects listen to: the sound playing on the computer, or a made-up demo.
async fn put_audio(State(app): State<Arc<App>>, req: Result<Json<AudioBody>, JsonRejection>) -> ApiResult<StatusCode> {
    let source = body(req)?.source;
    app.audio.set_source(source);
    app.persist.update(|c| c.audio.source = source);
    let _ = app.changes.send(());
    Ok(StatusCode::NO_CONTENT)
}

// ---- pictures --------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageQuery {
    width: u32,
    height: u32,
    /// How long each frame shows, in milliseconds, separated by commas. Left out for a still picture.
    delays: Option<String>,
}

fn parse_delays(text: Option<&str>) -> ApiResult<Vec<u32>> {
    let Some(text) = text else { return Ok(vec![0]) };
    text.split(',').map(|part| part.trim().parse::<u32>()).collect::<Result<Vec<_>, _>>().map_err(|_| {
        ApiError::new(StatusCode::BAD_REQUEST, "delays must be whole numbers of milliseconds separated by commas, one per frame")
    })
}

fn picture_error(e: PictureError) -> ApiError {
    let status = match &e {
        PictureError::Image(ImageError::TooBig { .. }) => StatusCode::PAYLOAD_TOO_LARGE,
        PictureError::Image(ImageError::TooMany | ImageError::LibraryFull { .. }) => StatusCode::CONFLICT,
        PictureError::Image(_) => StatusCode::BAD_REQUEST,
        PictureError::Disk(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError::new(status, e.to_string())
}

/// Keeps a picture for the picture effect. The body is the pixels as plain RGB, 3 bytes each, row by
/// row, frame after frame; the web UI decodes and shrinks the picture first, so the daemon needs no
/// image formats. `width` and `height` are of one frame; `delays` has one number per frame.
async fn put_image(
    State(app): State<Arc<App>>,
    Path(name): Path<String>,
    query: Result<Query<ImageQuery>, QueryRejection>,
    pixels: Bytes,
) -> ApiResult<StatusCode> {
    let Query(query) = query.map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.body_text()))?;
    let delays = parse_delays(query.delays.as_deref())?;
    let store = app.pictures.clone();
    let saved = tokio::task::spawn_blocking(move || store.put(&name, query.width, query.height, &pixels, &delays))
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    // Whether or not the file could be written, the picture may now be in use: tell the UI.
    let _ = app.changes.send(());
    saved.map_err(picture_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_image(State(app): State<Arc<App>>, Path(name): Path<String>) -> ApiResult<StatusCode> {
    let store = app.pictures.clone();
    let wanted = name.clone();
    let had = tokio::task::spawn_blocking(move || store.delete(&wanted))
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(picture_error)?;
    let _ = app.changes.send(());
    if had {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::new(StatusCode::NOT_FOUND, format!("there is no picture '{name}'")))
    }
}

// ---- presets and layouts ---------------------------------------------------------------

fn saved_name(raw: &str) -> ApiResult<String> {
    clean_name(raw).map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e))
}

fn missing(kind: &str, name: &str) -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, format!("there is no {kind} called '{name}'"))
}

fn too_many(kind: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, format!("at most {MAX_SAVED} {kind}s can be saved; delete one first"))
}

/// Saves the current look (effect, its settings, master brightness and gamma) under a name.
async fn save_preset(State(app): State<Arc<App>>, Path(name): Path<String>) -> ApiResult<StatusCode> {
    let name = saved_name(&name)?;
    let look = app.engine.snapshot();
    let preset = PresetConfig {
        effect: EffectConfig { id: look.effect.id.into(), params: look.effect.values.clone() },
        layers: look
            .layers
            .iter()
            .map(|l| LayerConfig {
                name: l.name.clone(),
                enabled: l.enabled,
                effect: EffectConfig { id: l.effect.id.into(), params: l.effect.values.clone() },
                blend: l.blend,
                opacity: l.opacity,
                targets: l.targets.clone(),
            })
            .collect(),
        brightness: look.brightness,
        gamma: look.gamma,
    };
    if app.persist.read(|c| !c.presets.contains_key(&name) && c.presets.len() >= MAX_SAVED) {
        return Err(too_many("preset"));
    }
    app.persist.update(|c| {
        c.presets.insert(name, preset);
    });
    let _ = app.changes.send(());
    Ok(StatusCode::NO_CONTENT)
}

async fn apply_preset(State(app): State<Arc<App>>, Path(name): Path<String>) -> ApiResult<StatusCode> {
    let preset = app.persist.read(|c| c.presets.get(&name).cloned()).ok_or_else(|| missing("preset", &name))?;
    // The whole stack. A look saved before layers existed has none: it is one layer showing its effect.
    let layers = if preset.layers.is_empty() { vec![LayerConfig::from_effect(preset.effect)] } else { preset.layers };
    app.engine.send(Command::SetLayers(layers)).await?;
    app.engine
        .send(Command::SetSettings(SettingsPatch { brightness: Some(preset.brightness), gamma: Some(preset.gamma), fps: None }))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_preset(State(app): State<Arc<App>>, Path(name): Path<String>) -> ApiResult<StatusCode> {
    if app.persist.read(|c| !c.presets.contains_key(&name)) {
        return Err(missing("preset", &name));
    }
    app.persist.update(|c| {
        c.presets.remove(&name);
    });
    let _ = app.changes.send(());
    Ok(StatusCode::NO_CONTENT)
}

/// Saves where the devices sit now, and how they are split, under a name.
async fn save_layout(State(app): State<Arc<App>>, Path(name): Path<String>) -> ApiResult<StatusCode> {
    let name = saved_name(&name)?;
    if app.persist.read(|c| !c.layouts.contains_key(&name) && c.layouts.len() >= MAX_SAVED) {
        return Err(too_many("layout"));
    }
    app.persist.update(|c| {
        let layout = LayoutConfig { devices: c.devices.clone(), splits: c.splits.clone() };
        c.layouts.insert(name, layout);
    });
    let _ = app.changes.send(());
    Ok(StatusCode::NO_CONTENT)
}

async fn apply_layout(State(app): State<Arc<App>>, Path(name): Path<String>) -> ApiResult<StatusCode> {
    let layout = app.persist.read(|c| c.layouts.get(&name).cloned()).ok_or_else(|| missing("layout", &name))?;
    app.engine.send(Command::ApplyLayout(layout.devices.clone())).await?;
    // Devices come and go as the splits change; they find their saved places in the layout.
    app.persist.update(|c| c.splits = layout.splits.clone());
    app.manager.replace_splits(layout.splits);
    let _ = app.changes.send(());
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_layout(State(app): State<Arc<App>>, Path(name): Path<String>) -> ApiResult<StatusCode> {
    if app.persist.read(|c| !c.layouts.contains_key(&name)) {
        return Err(missing("layout", &name));
    }
    app.persist.update(|c| {
        c.layouts.remove(&name);
    });
    let _ = app.changes.send(());
    Ok(StatusCode::NO_CONTENT)
}

async fn reset_layout(State(app): State<Arc<App>>) -> ApiResult<StatusCode> {
    app.engine.send(Command::ResetLayout).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- backends --------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum NewBackend {
    Openrgb { id: Option<String>, host: Option<String>, port: Option<u16> },
    Govee { id: Option<String>, addresses: Option<Vec<String>> },
    Sim { id: Option<String> },
}

async fn list_backends(State(app): State<Arc<App>>) -> Json<Vec<BackendStatus>> {
    Json(app.manager.statuses())
}

async fn add_backend(
    State(app): State<Arc<App>>,
    req: Result<Json<NewBackend>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<BackendStatus>)> {
    let cfg = match body(req)? {
        NewBackend::Openrgb { id, host, port } => BackendConfig::Openrgb {
            id: id.unwrap_or_else(|| app.manager.free_id("openrgb")),
            host: host.unwrap_or_else(|| "127.0.0.1".into()),
            port: port.unwrap_or(lumen_openrgb::proto::DEFAULT_PORT),
        },
        NewBackend::Govee { id, addresses } => BackendConfig::Govee {
            id: id.unwrap_or_else(|| app.manager.free_id("govee")),
            addresses: addresses.unwrap_or_default().into_iter().map(|a| a.trim().to_string()).collect(),
            ports: None,
        },
        NewBackend::Sim { id } => BackendConfig::Sim { id: id.unwrap_or_else(|| app.manager.free_id("sim")) },
    };
    let id = cfg.id().to_string();
    app.manager.start(cfg)?;
    let configs = app.manager.configs();
    app.persist.update(|c| c.backends = configs);
    let status = app.manager.statuses().into_iter().find(|s| s.id == id).expect("a started backend has a status");
    Ok((StatusCode::CREATED, Json(status)))
}

async fn remove_backend(State(app): State<Arc<App>>, Path(id): Path<String>) -> ApiResult<StatusCode> {
    if !app.manager.stop(&id) {
        return Err(ApiError::new(StatusCode::NOT_FOUND, format!("unknown backend '{id}'")));
    }
    let configs = app.manager.configs();
    app.persist.update(|c| c.backends = configs);
    Ok(StatusCode::NO_CONTENT)
}

// ---- websocket -------------------------------------------------------------------------

async fn ws_upgrade(State(app): State<Arc<App>>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| ws_session(socket, app))
}

/// Sends the full state on connect and again after every change; relays preview frames.
/// Slow clients skip frames (the channels drop the oldest) instead of slowing anyone else.
async fn ws_session(mut socket: WebSocket, app: Arc<App>) {
    // Subscribe before reading the state so no change can fall between the two.
    let mut changes = app.changes.subscribe();
    let mut frames = app.preview.subscribe();
    let mut shutdown = app.shutdown.subscribe();

    if socket.send(Message::Text(state_json(&app).into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            incoming = socket.recv() => match incoming {
                // Clients have nothing to tell us; reading keeps pings and closes flowing.
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                Some(Ok(_)) => {}
            },
            change = changes.recv() => match change {
                Ok(()) | Err(RecvError::Lagged(_)) => {
                    // Coalesce a burst of changes into one message.
                    while changes.try_recv().is_ok() {}
                    if socket.send(Message::Text(state_json(&app).into())).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Closed) => return,
            },
            frame = frames.recv() => match frame {
                Ok(bytes) => {
                    if socket.send(Message::Binary(Bytes::copy_from_slice(&bytes))).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
            _ = shutdown.changed() => return,
        }
    }
}

// ---- router ----------------------------------------------------------------------------

async fn api_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such API endpoint")
}

async fn no_ui() -> Html<&'static str> {
    Html(
        "<!doctype html><meta charset=utf-8><title>OpenLumen</title>\
         <body style=\"font:16px system-ui;max-width:42rem;margin:4rem auto;padding:0 1rem\">\
         <h1>OpenLumen is running</h1>\
         <p>The web UI has not been built yet. Run <code>npm install &amp;&amp; npm run build</code> \
         inside the <code>web</code> folder and restart, or start the dev server with <code>npm run dev</code>.</p>\
         <p>The API is up: <a href=\"/api/state\">/api/state</a>.</p>",
    )
}

pub fn router(app: Arc<App>, guard: Guard, web_dir: Option<std::path::PathBuf>) -> Router {
    let api = Router::new()
        .route("/api/state", get(get_state))
        .route("/api/effects", get(list_effects))
        .route("/api/effect", put(set_effect))
        .route("/api/effect/params", patch(set_params))
        .route("/api/audio", put(put_audio))
        .route("/api/scripts/{name}", get(get_script).put(put_script).delete(delete_script))
        .route("/api/script-check", post(check_script))
        .route("/api/script-examples", get(script_examples))
        .route("/api/layers", post(add_layer))
        .route("/api/layers/{id}", patch(patch_layer).delete(delete_layer))
        .route("/api/layers/{id}/move", post(move_layer))
        .route("/api/settings", patch(patch_settings))
        .route("/api/devices/{id}", patch(patch_device))
        .route("/api/splits/{id}", put(put_splits))
        .route("/api/locate/{id}", post(post_locate).delete(delete_locate))
        .route("/api/images/{name}", put(put_image).delete(delete_image).layer(DefaultBodyLimit::max(MAX_IMAGE_BYTES + 1024)))
        .route("/api/presets/{name}", put(save_preset).delete(delete_preset))
        .route("/api/presets/{name}/apply", post(apply_preset))
        .route("/api/layouts/{name}", put(save_layout).delete(delete_layout))
        .route("/api/layouts/{name}/apply", post(apply_layout))
        .route("/api/layout/reset", post(reset_layout))
        .route("/api/backends", get(list_backends).post(add_backend))
        .route("/api/backends/{id}", axum::routing::delete(remove_backend))
        .route("/api/{*rest}", any(api_not_found))
        .route("/ws", get(ws_upgrade))
        .with_state(app);
    let router = match web_dir {
        Some(dir) => api.fallback_service(ServeDir::new(dir)),
        None => api.fallback(no_ui),
    };
    router.layer(middleware::from_fn_with_state(Arc::new(guard), guard::middleware))
}
