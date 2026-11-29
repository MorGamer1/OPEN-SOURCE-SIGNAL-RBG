//! REST + WebSocket API and static serving of the web UI.
//!
//! ```text
//! GET    /api/state             everything the UI draws (effect, devices, backends, settings)
//! GET    /api/effects           the effect catalogue with parameter specs
//! PUT    /api/effect            {"id": "plasma", "params": {...}}   switch effect
//! PATCH  /api/effect/params     {"speed": 5, "color": "#ff0000"}    change parameters
//! PATCH  /api/settings          {"brightness", "gamma", "fps", "device_fps"}
//! PATCH  /api/devices/{id}      {"x", "y", "scale", "enabled", "brightness"}
//! PUT    /api/splits/{id}       {"parts": [{"name", "first", "count", "shape"}]}
//! POST   /api/layout/reset      pack all devices onto the canvas again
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
use axum::extract::rejection::JsonRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{any, get, patch, post, put};
use axum::{middleware, Json, Router};
use lumen_core::effects::REGISTRY;
use lumen_core::{ParamSpec, ParamValue};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;
use tower_http::services::ServeDir;

use crate::app::App;
use crate::backends::{BackendError, BackendStatus};
use crate::config::{validate_parts, BackendConfig, PartConfig};
use crate::engine::{Command, CommandError, DevicePatch, SettingsPatch, Snapshot};
use crate::guard::{self, Guard};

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
}

/// The JSON the UI renders from. Sent over HTTP on demand and over the WebSocket on change.
pub fn state_json(app: &App) -> String {
    let snapshot = app.engine.snapshot();
    let full = FullState {
        snapshot: &snapshot,
        settings: Settings { device_fps: app.persist.read(|c| c.device_fps) },
        backends: app.manager.statuses(),
        splits: app.persist.read(|c| c.splits.clone()),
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
    specs: Vec<ParamSpec>,
}

async fn list_effects() -> Json<Vec<EffectInfo>> {
    Json(REGISTRY.iter().map(|d| EffectInfo { id: d.id, name: d.name, description: d.description, specs: (d.specs)() }).collect())
}

// ---- commands --------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetEffectBody {
    id: String,
    #[serde(default)]
    params: BTreeMap<String, ParamValue>,
}

async fn set_effect(State(app): State<Arc<App>>, req: Result<Json<SetEffectBody>, JsonRejection>) -> ApiResult<StatusCode> {
    let SetEffectBody { id, params } = body(req)?;
    app.engine.send(Command::SetEffect { id, params }).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_params(State(app): State<Arc<App>>, req: Result<Json<BTreeMap<String, ParamValue>>, JsonRejection>) -> ApiResult<StatusCode> {
    app.engine.send(Command::SetParams(body(req)?)).await?;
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

async fn reset_layout(State(app): State<Arc<App>>) -> ApiResult<StatusCode> {
    app.engine.send(Command::ResetLayout).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- backends --------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum NewBackend {
    Openrgb { id: Option<String>, host: Option<String>, port: Option<u16> },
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
        .route("/api/settings", patch(patch_settings))
        .route("/api/devices/{id}", patch(patch_device))
        .route("/api/splits/{id}", put(put_splits))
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
