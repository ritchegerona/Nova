//! JARVIS dashboard server for NOVA.
//!
//! Serves the JARVIS web GUI over HTTP and drives the `App` + `VoiceSession`
//! over WebSocket, so the browser is a first-class frontend for NOVA:
//!
//! - Chat: send a message → a turn starts → streamed deltas flow back as JSON
//!   over the WebSocket
//! - Voice: server-host F5-style listen, local transcription via `whisper-cli`
//!   (or the provider's audio endpoint), replies spoken via macOS `say`;
//!   mic level and status broadcast to the HUD
//! - Voice-response chat: separate USER vs SPOKEN REPLY transcript
//!
//! Run with: `./target/debug/nova web` then open `http://localhost:8787`
//!
//! # Wire contract
//!
//! The protocol is a versioned envelope (`Envelope`, `PROTOCOL_VERSION`) whose
//! `type` is one of the documented event names. The earlier flat, unversioned
//! tags (`chat`, `delta`, `toast`, `voice_state`, …) stay accepted on input and
//! emitted on output so the shipped vanilla-JS dashboard in `assets/gui/` keeps
//! working unchanged.
//!
//! # Security boundary
//!
//! Loopback by default: the listener binds `127.0.0.1` and the WebSocket upgrade
//! rejects a non-loopback `Origin`. A `[web] token` adds bearer-token
//! authentication to every route when set, and is required for any non-loopback
//! bind (`WebConfig::allow_lan`).
//!
//! # Not forwarded
//!
//! `AgentEvent::ReasoningDelta` (the model's chain-of-thought) and
//! `AgentEvent::Snapshot` (raw pre-change file bytes) never cross this boundary.
//! Tool text is capped by [`safe_tool_text`] before it is sent. This is a hard
//! invariant, not a setting: the GUI must never receive internal reasoning.

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Query, State,
    },
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::{stream::StreamExt, SinkExt};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use crate::app::App;
use crate::voice::session::VoiceEvent;
use crate::voice::VoiceState;

/// Protocol version of the [`Envelope`]. Bump when a payload changes shape.
pub const PROTOCOL_VERSION: u32 = 1;

/// Hard cap on tool text sent to the browser. Tool output and error strings are
/// untrusted model/tool data and must never be unbounded on the wire.
const TOOL_TEXT_MAX: usize = 600;

/// Bound on a single outbound text frame. A chat delta is tiny; a tool
/// `detail` can be long, so it is clamped before serialization.
const MAX_FRAME_CHARS: usize = 16_384;

/// WebSocket ping interval. The client answers with a pong; a missed answer
/// is not an error (half-open sockets are reaped by the send path failing).
const PING_INTERVAL: Duration = Duration::from_secs(20);

/// How often the pump projects App state and emits changed events. Only
/// changed state is emitted, so a healthy connection's queue stays bounded
/// without dropping frames.
const PUMP_INTERVAL: Duration = Duration::from_millis(50);

/// Shared application state for all connected clients.
pub struct AppState {
    pub app: Arc<StdMutex<App>>,
    /// Web configuration (bind, token, asset root) captured at startup.
    pub web: crate::config::WebConfig,
    /// Every connection's outbound queue. The pump broadcasts to all of them.
    pub clients: Arc<StdMutex<Vec<ClientSink>>>,
    /// Directory the static frontend lives in.
    pub assets: PathBuf,
    /// The port this server listens on (a workspace switch restarts on it).
    pub port: u16,
    /// What the single pump has already sent. Shared so a joining browser's
    /// snapshot ends exactly where the live deltas resume (no gap, no repeat).
    proj: Arc<StdMutex<Projection>>,
    /// The provider model lists, cached: asking every provider takes seconds.
    models: Arc<StdMutex<Option<CachedModels>>>,
}

/// When the model list was fetched, and the provider groups it held.
type CachedModels = (std::time::Instant, Vec<serde_json::Value>);

/// How long a cached model list is served before providers are asked again.
const MODELS_TTL: Duration = Duration::from_secs(600);

impl Clone for AppState {
    fn clone(&self) -> Self {
        Self {
            app: self.app.clone(),
            web: self.web.clone(),
            clients: self.clients.clone(),
            assets: self.assets.clone(),
            port: self.port,
            proj: self.proj.clone(),
            models: self.models.clone(),
        }
    }
}

/// One connected browser: its outbound frame queue and its negotiated
/// session/conversation ids.
pub struct ClientSink {
    tx: tokio::sync::mpsc::UnboundedSender<Message>,
    session_id: String,
}

impl ClientSink {
    /// The session id this connection was assigned.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
}

/// Incoming messages from the browser, in either wire form.
///
/// The two forms are distinguished **by inspection, not by `#[serde(untagged)]`**:
/// an untagged enum tries variants in order and the envelope form accepts any
/// object carrying a `type` string, which would silently swallow every legacy
/// message. `parse_client_msg` looks for the envelope's `payload` wrapper and
/// falls back to the legacy flat tags.
#[derive(Debug)]
enum ClientMsg {
    /// Versioned envelope form: `{"protocol_version":1,"type":"…","payload":{…}}`.
    Envelope(EnvelopeIn),
    /// Legacy flat form: the tag and its fields are siblings.
    Legacy(LegacyMsg),
}

impl<'de> Deserialize<'de> for ClientMsg {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = serde_json::Value::deserialize(deserializer)?;
        parse_client_msg(raw).map_err(serde::de::Error::custom)
    }
}

/// Classifies one decoded JSON value into a client message.
///
/// A frame is an envelope when it carries a `payload` object (the wrapper the
/// React frontend sends). Everything else is the legacy flat form, so the
/// shipped vanilla-JS dashboard in `assets/gui/` keeps working unchanged.
fn parse_client_msg(raw: serde_json::Value) -> Result<ClientMsg, String> {
    let obj = raw
        .as_object()
        .ok_or_else(|| "expected a JSON object".to_string())?;
    let is_envelope = obj.get("payload").map(|p| p.is_object()).unwrap_or(false)
        || obj.contains_key("protocol_version");
    let kind = obj
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing type".to_string())?
        .to_string();
    let version = obj
        .get("protocol_version")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .unwrap_or(PROTOCOL_VERSION);
    if is_envelope {
        Ok(ClientMsg::Envelope(EnvelopeIn {
            protocol_version: version,
            kind,
            session_id: obj
                .get("session_id")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            request_id: obj
                .get("request_id")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            payload: obj
                .get("payload")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
        }))
    } else {
        // The legacy tags keep their sibling fields; the envelope-only keys are
        // dropped so the tagged enum never sees them.
        let mut flat = obj.clone();
        flat.remove("payload");
        flat.remove("protocol_version");
        flat.remove("session_id");
        flat.remove("request_id");
        flat.insert("type".to_string(), serde_json::Value::String(kind));
        // A `#[serde(tag)]` enum cannot be built from an owned map directly, so
        // round-trip through JSON into its `&str`-based Deserializer.
        serde_json::from_value::<LegacyMsg>(serde_json::Value::Object(flat))
            .map(ClientMsg::Legacy)
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Deserialize)]
struct EnvelopeIn {
    #[serde(default = "default_version")]
    protocol_version: u32,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    payload: serde_json::Value,
}

fn default_version() -> u32 {
    PROTOCOL_VERSION
}

/// The pre-envelope client message set, still understood so the shipped
/// vanilla-JS dashboard works unchanged. `parse_client_msg` decodes the
/// already-flattened object into this tagged enum.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum LegacyMsg {
    Chat {
        text: String,
    },
    VoiceToggle,
    VoiceSpeak {
        on: bool,
    },
    VoiceStatus,
    VoiceChatClear,
    /// Envelope events arriving without a `payload` wrapper are still
    /// understood, so a half-migrated client can send `{"type":"interrupt"}`.
    Interrupt,
}

/// Outgoing envelope. Every server message carries the protocol version, a
/// monotonic sequence number, the session id, a timestamp, and a typed
/// payload.
#[derive(Debug, Serialize)]
struct Envelope {
    protocol_version: u32,
    #[serde(rename = "type")]
    kind: String,
    seq: u64,
    session_id: String,
    ts: u64,
    payload: serde_json::Value,
}

/// Monotonic sequence shared by all connections, so a client can detect gaps
/// and order events without a clock.
static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// WebSocket upgrade query params. `token` is accepted here (as well as
/// `Authorization`) because a browser client cannot set headers.
#[derive(Debug, Deserialize, Default)]
struct WsQuery {
    token: Option<String>,
}

/// REST query for pagination/list endpoints.
#[derive(Debug, Deserialize, Default)]
struct ListQuery {
    #[serde(default)]
    limit: Option<usize>,
    /// Full-text search inside saved conversations.
    #[serde(default)]
    q: Option<String>,
}

pub struct WebServer {
    addr: SocketAddr,
    assets: PathBuf,
    web: crate::config::WebConfig,
}

impl WebServer {
    /// Builds a server from the configured bind address and asset root.
    pub fn new(addr: SocketAddr, assets: PathBuf) -> Self {
        Self {
            addr,
            assets,
            web: crate::config::WebConfig::default(),
        }
    }

    /// Same, with the `[web]` configuration (token, LAN policy) attached.
    pub fn with_config(addr: SocketAddr, assets: PathBuf, web: crate::config::WebConfig) -> Self {
        Self { addr, assets, web }
    }

    pub async fn run(
        self,
        app: Arc<StdMutex<App>>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let state = AppState {
            app,
            web: self.web.clone(),
            clients: Arc::new(StdMutex::new(Vec::new())),
            assets: self.assets.clone(),
            port: self.addr.port(),
            proj: Arc::new(StdMutex::new(Projection::default())),
            models: Arc::new(StdMutex::new(None)),
        };
        // Warm the model list so the header picker opens instantly.
        tokio::spawn(model_groups(state.clone(), false));
        // Start from what the App already holds (a restored session), so old
        // replies are not re-streamed as if they were new.
        if let (Ok(app), Ok(mut proj)) = (state.app.lock(), state.proj.lock()) {
            proj.prime(&app);
        }
        // Exactly one pump for the whole server. A pump per socket made every
        // open tab (or a reconnect) broadcast each delta again: the repeats.
        tokio::spawn(pump(state.clone()));

        // The versioned REST API as its own sub-router: the token layer is
        // applied to the whole subtree, so a route added later cannot be
        // forgotten and left unauthenticated.
        let api = Router::new()
            .route("/health", get(health))
            .route("/status", get(status))
            .route("/capabilities", get(capabilities))
            .route("/providers", get(providers))
            .route(
                "/providers/key",
                post(save_provider_key).delete(remove_provider_key),
            )
            .route("/models/favorite", post(toggle_model_favorite))
            .route(
                "/conversations",
                get(conversations).delete(delete_conversations),
            )
            .route("/conversations/resume", post(resume_conversation))
            .route("/overview", get(overview))
            .route("/extensions", get(extensions))
            .route("/undo", get(undoable).post(undo))
            .route("/schedule", post(schedule))
            .route("/documents", get(documents))
            .route("/insights", get(insights))
            .route("/open", post(open_file))
            .route("/terminal", post(terminal_run))
            .route("/models", get(list_models))
            .route("/users", get(get_users).put(put_users))
            .route("/transcript", get(full_transcript))
            .route("/export", post(export_pdf))
            .route("/model", post(set_model))
            .route("/voices", get(voices))
            .route("/system", get(system))
            .route("/workspace", get(workspace).post(switch_workspace))
            .route("/workspace/pick", post(pick_workspace))
            .route("/attach/pick", post(pick_attachments))
            .route("/voice", post(set_voice))
            .route("/stealth", post(set_stealth))
            .route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                require_token,
            ));

        let router = Router::new()
            // Root serves the bundle's index.html.
            .route("/", get(spa_fallback))
            // Liveness, deliberately unauthenticated: a probe must not need a
            // secret. The `/api/v1` subtree carries agent state and is
            // token-gated when a token is configured.
            .route("/health", get(health))
            .nest("/api/v1", api)
            // WebSocket for chat + voice.
            .route("/ws", get(ws_handler))
            // Everything unmatched lands here: a real asset file is served
            // with its real content type, anything else gets index.html so a
            // browser refresh on a deep link (`/settings`) still boots the app.
            //
            // This one handler replaces the alternatives, all of which failed
            // against a real `web/dist` build: `nest_service("/assets",
            // ServeDir)` double-prefixes and 404s every file; a bare
            // `{*path}` route is rejected by axum 0.7 at serve time; and
            // `fallback_service(ServeDir)` never wins over `.fallback`.
            .fallback(get(spa_fallback))
            .with_state(state);

        let listener = tokio::net::TcpListener::bind(self.addr).await?;
        eprintln!(
            "JARVIS dashboard listening on http://{} (protocol v{})",
            self.addr, PROTOCOL_VERSION
        );
        axum::serve(listener, router).await?;
        Ok(())
    }
}

/// Token gate for the `/api/v1` subtree.
///
/// No configured token means loopback binding is the only control (the
/// documented default). A configured token must be presented as
/// `Authorization: Bearer <token>`; the check is a constant-time-style compare
/// of equal-length strings so a wrong token cannot be timed.
async fn require_token(
    State(state): State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let Some(expected) = &state.web.token else {
        return next.run(req).await;
    };
    let bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        });
    let ok = bearer.is_some_and(|b| tokens_equal(b, expected));
    if ok {
        next.run(req).await
    } else {
        (StatusCode::UNAUTHORIZED, "token required").into_response()
    }
}

/// Equal-length compare over every byte, so a mismatch position is not
/// observable through timing.
fn tokens_equal(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.as_bytes()
        .iter()
        .zip(b.as_bytes())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

/// `GET /health` and `/api/v1/health`: liveness plus the protocol version.
async fn health() -> Response {
    Json(serde_json::json!({
        "status": "ok",
        "protocol_version": PROTOCOL_VERSION,
        "service": "nova-jarvis",
    }))
    .into_response()
}

/// `GET /api/v1/status`: agent/model/provider, voice, and connection state.
///
/// Never contains the API key, the token, or reasoning text.
async fn status(State(state): State<AppState>) -> Response {
    let guard = match state.app.lock() {
        Ok(a) => a,
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let voice = match guard.voice_session().state() {
        VoiceState::Idle => "idle",
        VoiceState::Listening { .. } => "listening",
        VoiceState::Transcribing => "transcribing",
        VoiceState::Speaking => "speaking",
    };
    let payload = serde_json::json!({
        "busy": guard.is_busy(),
        "model": guard.model_label(),
        "provider": guard.provider_label(),
        "voice": {
            "state": voice,
            "speak_replies": guard.voice_session().speak_replies(),
            "unavailable": guard.voice_session().unavailable(),
            "cannot_listen": guard.voice_session().cannot_listen(),
        },
        "theme": guard.cfg.theme,
        "offline": guard.cfg.offline,
        "tool_policy": guard.cfg.tool_policy.label(),
        "memory_attached": guard.memory_attached(),
        "stealth": guard.cfg.hacker.stealth,
    });
    Json(payload).into_response()
}

/// `GET /api/v1/capabilities`: what this build can actually do.
///
/// Feature-gated tools are reported by `cfg!(feature = …)` rather than assumed,
/// and voice backends report what is *detected* on this host, so the GUI can
/// show "unavailable" instead of offering a dead control.
async fn capabilities(State(state): State<AppState>) -> Response {
    let guard = match state.app.lock() {
        Ok(a) => a,
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let voice = guard.voice_session();
    let backends = voice.backends();
    Json(serde_json::json!({
        "protocol_version": PROTOCOL_VERSION,
        "voice": {
            "available": voice.unavailable().is_none(),
            "reason": voice.unavailable(),
            "cannot_listen": voice.cannot_listen(),
            "stt_backend": if backends.stt_local {"local"} else {"provider"},
            "tts_backend": if backends.tts_online {"online"} else if backends.tts_local {"local"} else {"provider"},
            "tts_engine": if backends.tts_online {"edge"} else if backends.tts_neural {"piper"} else if backends.tts_local {"say"} else {"provider"},
        },
        "tools": {
            "catalog": crate::tools::ToolSet::catalog()
                .iter()
                .map(|t| serde_json::json!({
                    "name": t.name,
                    "category": format!("{:?}", t.category),
                    "description": t.description,
                }))
                .collect::<Vec<_>>(),
        },
        "features": {
            "vpn": cfg!(feature = "vpn"),
            "tor": cfg!(feature = "tor"),
            "hacker_mode": guard.cfg.hacker.enabled,
            "memory": guard.memory_attached(),
        },
    }))
    .into_response()
}

/// A to Z for display. `PRESETS` keeps its own order, which NOVA matches by.
fn sort_by_label(list: &mut [serde_json::Value]) {
    list.sort_by_cached_key(|v| v["label"].as_str().unwrap_or_default().to_lowercase());
    for models in list.iter_mut().filter_map(|v| v["models"].as_array_mut()) {
        models.sort_by_cached_key(|m| m.as_str().unwrap_or_default().to_lowercase());
    }
}

/// `GET /api/v1/providers`: the active provider and the configured presets.
///
/// Keys are never included: only id, label, base_url and whether a key is set.
async fn providers(State(state): State<AppState>) -> Response {
    let guard = match state.app.lock() {
        Ok(a) => a,
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let mut presets: Vec<serde_json::Value> = guard
        .cfg
        .presets()
        .iter()
        .map(|p| {
            let active = p.id == guard.cfg.preset;
            let saved =
                guard.cfg.provider_key(p.id).is_some() || (active && guard.cfg.api_key.is_some());
            let env = p
                .key_env
                .is_some_and(|env| std::env::var(env).is_ok_and(|v| !v.trim().is_empty()));
            serde_json::json!({
                "id": p.id,
                "label": p.label,
                "base_url": p.base_url,
                "default_model": p.default_model,
                // Local servers (Ollama, LM Studio, …) need no key.
                "local": p.offline,
                // The Claude plan is "configured" when the program is there.
                "key_configured": saved
                    || env
                    || (p.id == crate::agent::claude_plan::PRESET_ID
                        && crate::agent::claude_plan::program().is_some()),
                // An env var wins over a saved key; the page says so instead of offering "Remove".
                "key_source": if env { "env" } else if saved { "saved" } else { "none" },
            })
        })
        .collect();
    sort_by_label(&mut presets);
    Json(serde_json::json!({
        "active": {
            "provider": guard.provider_label(),
            "preset": guard.cfg.preset,
            "model": guard.cfg.model,
            "base_url": guard.cfg.base_url,
            "key_configured": guard.cfg.api_key.is_some(),
        },
        "presets": presets,
    }))
    .into_response()
}

/// Dashboard user profiles (name + avatar), shown in the chat. Display only:
/// not accounts, no passwords. Stored in `users.json` beside `config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct UserProfile {
    id: String,
    name: String,
    /// `null` (person icon), `"logo"` (NOVA emblem) or an image data URL.
    avatar: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Users {
    active: String,
    users: Vec<UserProfile>,
}

const USERS_MAX: usize = 20;
/// An avatar is resized to 256 px by the dashboard; this leaves ample room.
const AVATAR_MAX_BYTES: usize = 400 * 1024;

impl Users {
    fn default_list() -> Self {
        Users {
            active: "master".into(),
            users: vec![UserProfile {
                id: "master".into(),
                name: "Sir".into(),
                avatar: None,
            }],
        }
    }

    /// Everything from the browser is checked before it is stored.
    fn validate(&self) -> Result<(), &'static str> {
        if self.users.is_empty() || self.users.len() > USERS_MAX {
            return Err("keep between 1 and 20 users");
        }
        let mut ids = std::collections::HashSet::new();
        for u in &self.users {
            let id_ok = !u.id.is_empty()
                && u.id.len() <= 40
                && u.id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !id_ok || !ids.insert(u.id.as_str()) {
                return Err("invalid user id");
            }
            let name = u.name.trim();
            if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
                return Err("a name needs 1 to 40 characters");
            }
            if let Some(a) = &u.avatar {
                let image = [
                    "data:image/png;base64,",
                    "data:image/jpeg;base64,",
                    "data:image/webp;base64,",
                ]
                .iter()
                .any(|p| a.starts_with(p));
                if a != "logo" && !image {
                    return Err("an avatar must be a PNG, JPEG or WebP picture");
                }
                if a.len() > AVATAR_MAX_BYTES {
                    return Err("that picture is too large");
                }
            }
        }
        if !ids.contains(self.active.as_str()) {
            return Err("the active user does not exist");
        }
        Ok(())
    }
}

/// `users.json` beside the config file; `None` when persistence is off (tests).
fn users_path(app: &App) -> Option<PathBuf> {
    app.cfg
        .store_path
        .as_ref()?
        .parent()
        .map(|d| d.join("users.json"))
}

async fn get_users(State(state): State<AppState>) -> Response {
    let path = match state.app.lock() {
        Ok(app) => users_path(&app),
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let users = match path {
        Some(p) => tokio::fs::read_to_string(&p)
            .await
            .ok()
            .and_then(|t| serde_json::from_str::<Users>(&t).ok())
            .filter(|u| u.validate().is_ok())
            .unwrap_or_else(Users::default_list),
        None => Users::default_list(),
    };
    Json(users).into_response()
}

/// `PUT /api/v1/users`: replaces the whole list (add, remove, rename, avatar, active).
async fn put_users(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    if body.len() > USERS_MAX * (AVATAR_MAX_BYTES + 1024) {
        return (StatusCode::PAYLOAD_TOO_LARGE, "too large").into_response();
    }
    let Ok(users) = serde_json::from_str::<Users>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    if let Err(e) = users.validate() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error": e})),
        )
            .into_response();
    }
    let path = match state.app.lock() {
        Ok(app) => users_path(&app),
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let Some(path) = path else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"error": "saving is disabled"})),
        )
            .into_response();
    };
    let text = serde_json::to_string_pretty(&users).unwrap_or_default();
    let saved = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, &path)
    })
    .await;
    match saved {
        Ok(Ok(())) => Json(users).into_response(),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": "could not save users"})),
        )
            .into_response(),
    }
}

/// `GET /api/v1/transcript`: the whole conversation (every entry, not the
/// last-N snapshot the socket sends), for exports. Reasoning is never included.
async fn full_transcript(State(state): State<AppState>) -> Response {
    let app = match state.app.lock() {
        Ok(a) => a,
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let ms = |t: std::time::SystemTime| {
        t.duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    };
    let entries: Vec<serde_json::Value> = app
        .entries
        .iter()
        .map(|e| {
            serde_json::json!({
                "role": match e.role {
                    crate::app::EntryRole::User => "user",
                    crate::app::EntryRole::Assistant => "assistant",
                    crate::app::EntryRole::System => "system",
                },
                "text": e.text,
                "error": e.error,
                "at": ms(e.at),
                "elapsed_ms": e.elapsed.map(|d| d.as_millis() as u64),
                "model": e.model,
                "tokens": e.usage.as_ref().map(|u| u.total_tokens),
                "tools": e.tools.iter().map(|t| serde_json::json!({
                    "name": t.name,
                    "detail": safe_tool_text(&t.detail),
                    "ok": t.ok,
                    "running": t.running,
                    "error": t.error.as_deref().map(safe_tool_text),
                    "preview": t.preview.as_deref().map(safe_tool_block),
                    "output": t.output.as_deref().map(safe_tool_block),
                    "elapsed_ms": t.elapsed.map(|d| d.as_millis() as u64),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Json(serde_json::json!({
        "entries": entries,
        "provider": app.provider_label(),
        "model": app.cfg.model,
        "workspace": app.cwd().display().to_string(),
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
struct ExportRequest {
    /// `chat` or `report`: names the file.
    kind: String,
    title: String,
    /// The document body, rendered by the dashboard.
    html: String,
}

/// Largest export body accepted.
const EXPORT_MAX_HTML: usize = 16 * 1024 * 1024;

/// Minimal HTML escaping for text placed into the export shell.
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// No scripts and no network in an export: only inline styles and inline images.
/// (Chrome's `scriptEnabled=false` switch stops `--print-to-pdf` from printing.)
const EXPORT_CSP: &str =
    "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:";

/// The export's fixed print stylesheet and page shell around `body`.
fn export_document(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{}\"><title>{}</title><style>{}</style></head><body>{}</body></html>",
        EXPORT_CSP,
        escape_html(title),
        include_str!("../assets/export.css"),
        body
    )
}

/// `POST /api/v1/export`: prints the dashboard's export HTML to a PDF with
/// headless Chrome (a CSP blocks scripts and network) into `<workspace>/exports/`.
async fn export_pdf(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(req) = serde_json::from_str::<ExportRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let bad = |m: &str| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error": m})),
        )
            .into_response()
    };
    if !matches!(req.kind.as_str(), "chat" | "report") {
        return bad("kind must be chat or report");
    }
    if req.html.len() > EXPORT_MAX_HTML {
        return bad("export too large");
    }
    let Some(browser) = crate::tools::browser_tools::BrowserTools::find_browser() else {
        return bad(
            "no Chrome/Chromium found to make the PDF (install Chrome or set NOVA_BROWSER)",
        );
    };
    let root = match state.app.lock() {
        Ok(app) => app.cwd().to_path_buf(),
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let result = tokio::task::spawn_blocking(move || -> Result<(String, u64), String> {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let name = format!("nova-{}-{stamp}.pdf", req.kind);
        let dir = root.join("exports");
        std::fs::create_dir_all(&dir).map_err(|e| format!("create exports/: {e}"))?;
        let work = std::env::temp_dir().join(format!(
            "nova-export-{}-{}",
            std::process::id(),
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        // Removed however this returns.
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(work.clone());
        let html = work.join("export.html");
        std::fs::write(&html, export_document(&req.title, &req.html)).map_err(|e| e.to_string())?;
        let out = dir.join(&name);
        let status = std::process::Command::new(&browser)
            .args([
                "--headless=new",
                "--disable-gpu",
                "--no-first-run",
                "--no-pdf-header-footer",
                // Nothing in an export needs the network: a dead proxy blocks it.
                "--proxy-server=127.0.0.1:9",
                "--proxy-bypass-list=<-loopback>",
            ])
            .arg(format!(
                "--user-data-dir={}",
                work.join("profile").display()
            ))
            .arg(format!("--print-to-pdf={}", out.display()))
            .arg(format!("file://{}", html.display()))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| format!("start browser: {e}"))?;
        let bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
        if !status.success() || bytes == 0 {
            return Err("the browser did not produce a PDF".into());
        }
        Ok((format!("exports/{name}"), bytes))
    })
    .await;
    match result {
        Ok(Ok((path, bytes))) => {
            Json(serde_json::json!({"path": path, "bytes": bytes})).into_response()
        }
        Ok(Err(e)) => bad(&e),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "export failed").into_response(),
    }
}

/// `GET /api/v1/models`: every model the usable providers serve, grouped by
/// provider (the same list as the TUI's `/models`). Never includes keys.
#[derive(Debug, Deserialize)]
struct ModelsQuery {
    #[serde(default)]
    refresh: bool,
}

async fn list_models(State(state): State<AppState>, Query(q): Query<ModelsQuery>) -> Response {
    let Some(mut groups) = model_groups(state.clone(), q.refresh).await else {
        return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response();
    };
    let Ok(app) = state.app.lock() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response();
    };
    sort_by_label(&mut groups);
    let active = serde_json::json!({"preset": app.cfg.preset, "model": app.cfg.model});
    Json(serde_json::json!({"active": active, "groups": groups, "favorites": app.cfg.model_favorites})).into_response()
}

/// The grouped model list, from the cache unless it is stale or `refresh`.
async fn model_groups(state: AppState, refresh: bool) -> Option<Vec<serde_json::Value>> {
    if !refresh {
        if let Some((at, groups)) = state.models.lock().ok()?.as_ref() {
            if at.elapsed() < MODELS_TTL {
                return Some(groups.clone());
            }
        }
    }
    let fetch = state.app.lock().ok()?.fetch_model_groups();
    let groups: Vec<serde_json::Value> = fetch
        .await
        .into_iter()
        .map(|g| serde_json::json!({"id": g.id, "label": g.label, "models": g.models}))
        .collect();
    // An empty answer (offline, no keys) is not cached, so the next open retries.
    if !groups.is_empty() {
        *state.models.lock().ok()? = Some((std::time::Instant::now(), groups.clone()));
    }
    Some(groups)
}

#[derive(Debug, Deserialize)]
struct ModelRequest {
    provider: String,
    model: String,
}

/// `POST /api/v1/model`: switches provider and model (refused while a task runs).
async fn set_model(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(req) = serde_json::from_str::<ModelRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let model = req.model.trim();
    let bad = |m: &str| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error": m})),
        )
            .into_response()
    };
    if model.is_empty() || model.len() > 200 || model.chars().any(char::is_control) {
        return bad("invalid model name");
    }
    if !crate::config::PRESETS.iter().any(|p| p.id == req.provider) {
        return bad("unknown provider");
    }
    let mut app = match state.app.lock() {
        Ok(a) => a,
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    if app.is_busy() {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({"error": "NOVA is working; switch the model when the task ends"})),
        )
            .into_response();
    }
    match app.switch_model(&req.provider, model) {
        Ok(note) => Json(serde_json::json!({
            "provider": app.provider_label(),
            "preset": app.cfg.preset,
            "model": app.cfg.model,
            "note": note,
        }))
        .into_response(),
        Err(e) => bad(&e),
    }
}

#[derive(Debug, Deserialize)]
struct KeyRequest {
    provider: String,
    #[serde(default)]
    key: String,
    /// Save even when the check fails (provider down, or `/models` needs more than a key).
    #[serde(default)]
    save_anyway: bool,
}

/// Why a key check failed, in words that never contain the key or the
/// provider's raw error body (some providers echo the key back in it).
fn key_check_reason(err: &str) -> &'static str {
    let e = err.to_ascii_lowercase();
    if [
        "401",
        "403",
        "unauthorized",
        "forbidden",
        "invalid api key",
        "invalid_api_key",
        "authentication",
    ]
    .iter()
    .any(|w| e.contains(w))
    {
        "the provider rejected this key"
    } else if e.contains("timed out") || e.contains("timeout") {
        "the provider did not answer in time"
    } else {
        "could not reach the provider to check the key"
    }
}

/// `POST /api/v1/providers/key`: checks a provider key by listing that
/// provider's models, then saves it in the config (`0600`). The key is
/// never echoed back, not even in errors. Refused for the active provider
/// while a task runs (its client is rebuilt).
async fn save_provider_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(req) = serde_json::from_str::<KeyRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let bad = |m: &str| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error": m})),
        )
            .into_response()
    };
    let id = req.provider.trim().to_ascii_lowercase();
    let key = req.key.trim().to_string();
    let Some(preset) = crate::config::PRESETS.iter().find(|p| p.id == id) else {
        return bad("unknown provider");
    };
    if preset.offline {
        return bad("this provider runs on your computer and needs no key");
    }
    if key.is_empty() || key.len() > 512 || key.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return bad("that does not look like an API key");
    }
    use crate::agent::provider::AgentProvider as _;
    let check = match crate::agent::openai::OpenAiProvider::with_endpoint(
        preset.base_url,
        Some(key.clone()),
    ) {
        Ok(p) => match tokio::time::timeout(Duration::from_secs(20), p.list_models()).await {
            Ok(Ok(models)) => Ok(models.len()),
            Ok(Err(e)) => Err(key_check_reason(&e.to_string())),
            Err(_) => Err("the provider did not answer in time"),
        },
        Err(e) => Err(key_check_reason(&e.to_string())),
    };
    if let Err(reason) = check {
        if !req.save_anyway {
            return bad(reason);
        }
    }
    {
        let mut app = match state.app.lock() {
            Ok(a) => a,
            Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
        };
        if id == app.cfg.preset && app.is_busy() {
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({"error": "NOVA is working; change this key when the task ends"})),
            )
                .into_response();
        }
        if let Err(e) = app.set_provider_key(&id, &key) {
            return bad(&e);
        }
    }
    // The next model list must include (or drop) this provider.
    if let Ok(mut cache) = state.models.lock() {
        *cache = None;
    }
    Json(serde_json::json!({
        "provider": id,
        "key_configured": true,
        "checked": check.is_ok(),
        "models": check.ok(),
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
struct ProviderRef {
    provider: String,
}

/// `DELETE /api/v1/providers/key`: forgets a saved provider key.
async fn remove_provider_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(req) = serde_json::from_str::<ProviderRef>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let id = req.provider.trim().to_ascii_lowercase();
    let bad = |m: &str| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error": m})),
        )
            .into_response()
    };
    if !crate::config::PRESETS.iter().any(|p| p.id == id) {
        return bad("unknown provider");
    }
    {
        let mut app = match state.app.lock() {
            Ok(a) => a,
            Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
        };
        if id == app.cfg.preset && app.is_busy() {
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({"error": "NOVA is working; change this key when the task ends"})),
            )
                .into_response();
        }
        if let Err(e) = app.set_provider_key(&id, "") {
            return bad(&e);
        }
    }
    if let Ok(mut cache) = state.models.lock() {
        *cache = None;
    }
    Json(serde_json::json!({"provider": id, "key_configured": false})).into_response()
}

#[derive(Debug, Deserialize)]
struct FavoriteRequest {
    model: String,
}

/// `POST /api/v1/models/favorite`: stars or unstars a model (shared with the TUI's favorites).
async fn toggle_model_favorite(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(req) = serde_json::from_str::<FavoriteRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let model = req.model.trim();
    if model.is_empty() || model.len() > 200 || model.chars().any(char::is_control) {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error": "invalid model name"})),
        )
            .into_response();
    }
    let mut app = match state.app.lock() {
        Ok(a) => a,
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let favorite = app.cfg.toggle_model_favorite(model);
    Json(serde_json::json!({"model": model, "favorite": favorite, "favorites": app.cfg.model_favorites})).into_response()
}

/// `GET /api/v1/conversations`: saved sessions, newest first.
/// What the agent is aware of right now, for the dashboard's situational
/// panels: workspace files, the task queue (with schedules), memory, and the
/// prompts waiting behind the current turn. Read-only; every string is bounded.
/// Plugins and MCP servers, names only: arguments and environment can hold
/// secrets. Read-only on purpose, adding a server means running a program.
/// The session cookie each connector site leaves once the owner signs in.
const SESSION_COOKIES: [(&str, &str); 3] = [
    ("github.com", "user_session"),
    ("google.com", "SID"),
    ("facebook.com", "c_user"),
];

/// Sites NOVA's own browser holds a live session cookie for. Reads names and
/// expiry only, never a value.
fn signed_in(profiles: &std::path::Path) -> std::collections::BTreeSet<&'static str> {
    use rusqlite::{Connection, OpenFlags};
    let mut sites = std::collections::BTreeSet::new();
    for profile in std::fs::read_dir(profiles).into_iter().flatten().flatten() {
        for file in ["Default/Cookies", "Default/Network/Cookies"] {
            let path = profile.path().join(file);
            if !path.is_file() {
                continue;
            }
            // `immutable`: the running browser holds a lock on the file.
            let uri = format!(
                "file:{}?immutable=1",
                path.to_string_lossy()
                    .replace('%', "%25")
                    .replace('?', "%3f")
                    .replace('#', "%23")
            );
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
            let Ok(db) = Connection::open_with_flags(uri, flags) else {
                continue;
            };
            for (site, name) in SESSION_COOKIES {
                // Chrome counts microseconds from 1601; 0 lasts until it closes.
                let found = db.query_row(
                    "SELECT 1 FROM cookies WHERE host_key IN (?1, '.' || ?1) AND name = ?2
                     AND (expires_utc = 0 OR expires_utc > (unixepoch() + 11644473600) * 1000000)",
                    [site, name],
                    |_| Ok(()),
                );
                if found.is_ok() {
                    sites.insert(site);
                }
            }
        }
    }
    sites
}

async fn extensions(State(state): State<AppState>) -> Response {
    let names = match state.app.lock() {
        Ok(app) => app.mcp_names(),
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let mut mcp: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for (server, tool) in names.iter().filter_map(|n| n.split_once("__")) {
        mcp.entry(server).or_default().push(tool);
    }
    let plugins = tokio::task::spawn_blocking(|| {
        crate::tools::skill_library::groups(&crate::tools::skill_library::roots())
    })
    .await
    .unwrap_or_default();
    let config = dirs::config_dir().map(|d| d.join("nova").join("mcp.json"));
    // Asked for but with no tools: they failed to start or to answer.
    let failed: Vec<String> = crate::mcp_tools::configured_names()
        .into_iter()
        .filter(|name| !mcp.contains_key(name.as_str()))
        .collect();
    let sites = tokio::task::spawn_blocking(|| {
        dirs::cache_dir().map(|d| signed_in(&d.join("ms-playwright-mcp")))
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_default();
    Json(serde_json::json!({
        "signed_in": sites,
        "plugins": plugins,
        "mcp": mcp,
        "mcp_failed": failed,
        "mcp_config": config,
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum ScheduleRequest {
    Create {
        name: String,
        prompt: String,
        schedule: String,
    },
    Pause {
        id: u64,
    },
    Resume {
        id: u64,
    },
    Delete {
        id: u64,
    },
}

/// The owner's scheduled tasks. There is no agent tool for this.
async fn schedule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ScheduleRequest>,
) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(app) = state.app.lock() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response();
    };
    let mut tasks = app.tasks_mut();
    let done = match req {
        ScheduleRequest::Create {
            name,
            prompt,
            schedule,
        } => {
            let prompt = prompt.trim();
            !prompt.is_empty()
                && prompt.len() <= 8_000
                && tasks
                    .add_scheduled(
                        clamp_chars(name.trim(), 80).to_string(),
                        prompt.to_string(),
                        &schedule,
                    )
                    .is_some()
        }
        ScheduleRequest::Pause { id } => tasks.set_paused(id, true),
        ScheduleRequest::Resume { id } => tasks.set_paused(id, false),
        ScheduleRequest::Delete { id } => tasks.remove(id),
    };
    if done {
        Json(serde_json::json!({"ok": true})).into_response()
    } else {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "that task or schedule is not valid"})),
        )
            .into_response()
    }
}

async fn undoable(State(state): State<AppState>) -> Response {
    match state.app.lock() {
        Ok(app) => Json(serde_json::json!({"files": app.undoable_files()})).into_response(),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    }
}

async fn undo(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(mut app) = state.app.lock() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response();
    };
    if app.is_busy() {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({"error": "NOVA is working; undo when the task ends"})),
        )
            .into_response();
    }
    Json(app.undo_last_changes()).into_response()
}

async fn overview(State(state): State<AppState>) -> Response {
    let (cwd, tasks, queue, memory, findings_path) = match state.app.lock() {
        Ok(app) => (
            app.cwd().to_path_buf(),
            app.task_list()
                .iter()
                .rev()
                .take(OVERVIEW_ROWS)
                .map(|t| {
                    serde_json::json!({
                        "id": t.id,
                        "name": t.name,
                        "paused": t.paused,
                        "result": t.result.as_deref().map(|r| clamp_chars(r, 600)),
                        "prompt": clamp_chars(&t.prompt, 240),
                        "status": t.status,
                        "schedule": t.schedule,
                        "next_run": t.next_run,
                        "updated_at": t.updated_at,
                    })
                })
                .collect::<Vec<_>>(),
            app.prompt_queue_items(OVERVIEW_ROWS),
            app.memory_engine(),
            app.cfg
                .hacker
                .store
                .then(crate::hacker::store::FindingsStore::default_path),
        ),
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    // Ambient insights: failed tasks plus the newest hacker findings, newest
    // first. Pure derivation over data already read above / on the blocking
    // pool — no new store, no new I/O path.
    let task_insights = tasks
        .iter()
        .filter(|t| t["status"] == "failed")
        .map(|t| {
            serde_json::json!({
                "kind": "task_failed",
                "text": t["prompt"],
                "at": t["updated_at"],
            })
        })
        .collect::<Vec<_>>();
    // Directory, SQLite memory and findings reads stay off the async workers.
    let blocking = tokio::task::spawn_blocking(move || {
        (
            workspace_listing(&cwd),
            memory_overview(memory.as_deref()),
            recent_findings(findings_path.as_deref()),
        )
    })
    .await;
    let (workspace, memory, finding_insights) = match blocking {
        Ok(v) => v,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "overview failed").into_response(),
    };
    // Both lists already come back newest-first (SQL `ORDER BY id DESC` for
    // findings, `.rev()` over the task log above); `at` is a different shape
    // per kind (a SQLite datetime string vs. a unix timestamp), so findings
    // and failed tasks are concatenated rather than merge-sorted together.
    let mut insights = finding_insights;
    insights.extend(task_insights);
    insights.truncate(8);
    Json(serde_json::json!({
        "workspace": workspace,
        "tasks": tasks,
        "queue": queue.iter().map(|q| clamp_chars(q, 240)).collect::<Vec<_>>(),
        "memory": memory,
        "insights": insights,
    }))
    .into_response()
}

/// The newest few hacker findings, worded as ambient notices. `None` when
/// findings persistence is off or the store can't be read — never an error,
/// this is a nice-to-have feed, not a required one.
fn recent_findings(path: Option<&std::path::Path>) -> Vec<serde_json::Value> {
    let Some(path) = path else { return Vec::new() };
    let Ok(store) = crate::hacker::store::FindingsStore::open(path) else {
        return Vec::new();
    };
    store
        .findings(None, 5)
        .unwrap_or_default()
        .into_iter()
        .map(|f| {
            serde_json::json!({
                "kind": "finding",
                "text": format!("{} on {}", f.title, f.target),
                "severity": f.severity,
                "at": f.created_at,
            })
        })
        .collect()
}

#[derive(Debug, Deserialize)]
struct OpenRequest {
    /// Workspace-relative path, as the overview lists it.
    path: String,
}

/// `POST /api/v1/open`: shows a workspace file in its installed app.
///
/// Cross-site guard: a plain form or `text/plain` POST from another website
/// reaches a loopback server without a CORS preflight, so this demands a JSON
/// content type (which forces one, and no CORS headers are served) and a
/// loopback `Origin` when one is sent. Paths stay inside the workspace, and
/// files that would run code are refused by the opener.
/// A browser POST that cannot come from another website: JSON content type
/// (forces a CORS preflight, and no CORS headers are served) and, when sent,
/// a loopback `Origin`.
fn same_site_json(headers: &HeaderMap) -> bool {
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    let origin_ok = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .is_none_or(origin_starts_with_loopback);
    json && origin_ok
}

async fn open_file(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(req) = serde_json::from_str::<OpenRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let root = match state.app.lock() {
        Ok(app) => app.cwd().to_path_buf(),
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let result = tokio::task::spawn_blocking(move || {
        // An absolute path is fine when it points inside the workspace.
        let asked = std::path::Path::new(req.path.trim());
        let rel = if asked.is_absolute() {
            asked.strip_prefix(&root).unwrap_or(asked)
        } else {
            asked
        };
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err("path must stay inside the workspace".to_string());
        }
        // Canonicalize both: a symlink inside the workspace cannot point out.
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        let target = root
            .join(rel)
            .canonicalize()
            .map_err(|_| "not found".to_string())?;
        if !target.starts_with(&root) {
            return Err("path must stay inside the workspace".to_string());
        }
        crate::tools::document_tools::open_with_installed_app(&target, None)
            .map(|with| (target.display().to_string(), with))
            .map_err(|e| e.to_string())
    })
    .await;
    match result {
        Ok(Ok((path, with))) => {
            Json(serde_json::json!({"opened": path, "with": with})).into_response()
        }
        Ok(Err(e)) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error": e})),
        )
            .into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "open failed").into_response(),
    }
}

/// Online voices offered in the picker: (Edge id, label). A whitelist, so a
/// request can only ever select one of these. Each was listened to by pitch on
/// 2026-12-28: the male ones speak at 100-137 Hz (Guy at 153), the female ones at 176-222.
const EDGE_VOICES: &[(&str, &str)] = &[
    ("fil-PH-AngeloNeural", "Angelo · Filipino · male"),
    ("fil-PH-BlessicaNeural", "Blessica · Filipino · female"),
    (
        "en-US-ChristopherNeural",
        "Christopher · American · male, deep",
    ),
    ("en-US-EricNeural", "Eric · American · male, deep"),
    ("en-US-AndrewNeural", "Andrew · American · male"),
    ("en-US-GuyNeural", "Guy · American · male, higher pitch"),
    ("en-US-BrianNeural", "Brian · American · male"),
    ("en-US-RogerNeural", "Roger · American · male"),
    ("en-US-SteffanNeural", "Steffan · American · male"),
    ("en-US-AriaNeural", "Aria · American · female"),
    ("en-US-JennyNeural", "Jenny · American · female"),
    ("en-GB-RyanNeural", "Ryan · British · male"),
    ("en-GB-SoniaNeural", "Sonia · British · female"),
];

fn edge_is_female(id: &str) -> bool {
    EDGE_VOICES
        .iter()
        .any(|(v, label)| *v == id && label.contains("female"))
}

/// The offline voices `setup-voice.sh` installs, measured the same way.
/// `None` for a voice the owner added.
fn piper_is_female(stem: &str) -> Option<bool> {
    match stem {
        "en_US-joe-medium" | "en_GB-northern_english_male-medium" => Some(false),
        "en_GB-vctk-medium" => Some(true),
        _ => None,
    }
}

/// The offline voice to save with an online one: the chosen one, unless it is
/// known to be of the other gender and an installed one matches.
fn matching_backup(
    female: bool,
    chosen: Option<&str>,
    installed: &[std::path::PathBuf],
) -> Option<String> {
    let chosen = chosen.map(str::to_string);
    if chosen.as_deref().and_then(piper_is_female) != Some(!female) {
        return chosen;
    }
    installed
        .iter()
        .filter_map(|p| p.file_stem()?.to_str())
        .find(|s| piper_is_female(s) == Some(female))
        .map(str::to_string)
        .or(chosen)
}

/// Installed offline Piper voices: `*.onnx` with their `.json`, beside the
/// configured one (or in the default voices folder).
fn piper_voices(current: Option<&str>) -> Vec<std::path::PathBuf> {
    let dir = current
        .and_then(|p| std::path::Path::new(p).parent().map(|d| d.to_path_buf()))
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/share/nova/piper/voices")));
    let Some(dir) = dir else { return Vec::new() };
    let mut found: Vec<_> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "onnx"))
        .filter(|p| {
            let mut json = p.as_os_str().to_owned();
            json.push(".json");
            std::path::Path::new(&json).exists()
        })
        .collect();
    found.sort();
    found
}

/// Splits a chain into (edge voice, mms on).
fn parse_chain(chain: Option<&str>) -> (Option<String>, bool) {
    let mut edge = None;
    let mut mms = false;
    for e in chain.unwrap_or("").split(',').map(str::trim) {
        let (engine, choice) = e.split_once(':').unwrap_or((e, ""));
        match engine {
            "edge" => {
                edge = Some(
                    if choice.is_empty() {
                        "fil-PH-AngeloNeural"
                    } else {
                        choice
                    }
                    .to_string(),
                )
            }
            "mms" => mms = true,
            _ => {}
        }
    }
    (edge, mms)
}

/// `GET /api/v1/voices`: what the voice picker offers, and the current choice.
async fn voices(State(state): State<AppState>) -> Response {
    let (chain, piper) = match state.app.lock() {
        Ok(app) => app.reply_voice(),
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let (edge, mms) = parse_chain(chain.as_deref());
    let current_piper = piper
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_stem())
        .map(|s| s.to_string_lossy().into_owned());
    let mms_installed = dirs::home_dir().is_some_and(|h| {
        h.join(".local/share/nova/voices/mms-tts-tgl/model.safetensors")
            .exists()
    });
    Json(serde_json::json!({
        "online": EDGE_VOICES.iter().map(|(id, label)| serde_json::json!({"id": id, "label": label})).collect::<Vec<_>>(),
        "offline": piper_voices(piper.as_deref()).iter().filter_map(|p| p.file_stem()).map(|s| {
            let id = s.to_string_lossy().into_owned();
            serde_json::json!({"female": piper_is_female(&id), "id": id})
        }).collect::<Vec<_>>(),
        "mms_installed": mms_installed,
        "current": {"edge": edge, "mms": mms, "piper": current_piper},
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
struct VoiceRequest {
    /// Edge voice id from the whitelist, or null for offline only.
    edge: Option<String>,
    /// Meta MMS Tagalog as the offline backup.
    #[serde(default)]
    mms: bool,
    /// Offline Piper voice name (file stem) from `/voices`, or null to keep.
    piper: Option<String>,
}

/// `POST /api/v1/voice`: switches the reply voice now (saved to config) and
/// speaks a short sample in it.
async fn set_voice(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(req) = serde_json::from_str::<VoiceRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let reject = |e: &str| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({"error": e})),
        )
            .into_response()
    };
    let edge = match req.edge.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
        None => None,
        Some(id) => match EDGE_VOICES.iter().find(|(v, _)| *v == id) {
            Some((v, _)) => Some(*v),
            None => return reject("unknown online voice"),
        },
    };
    let app = state.app.clone();
    let result = tokio::task::spawn_blocking(move || {
        let mut app = app.lock().map_err(|_| "app unavailable".to_string())?;
        let (_, current) = app.reply_voice();
        let installed = piper_voices(current.as_deref());
        let female = edge.map(edge_is_female);
        let backup = match female {
            Some(female) => matching_backup(female, req.piper.as_deref(), &installed),
            None => req.piper.clone(),
        };
        let piper = match backup.as_deref() {
            None => None,
            Some(name) => Some(
                installed
                    .into_iter()
                    .find(|p| p.file_stem().is_some_and(|s| s == name))
                    .ok_or_else(|| "unknown offline voice".to_string())?
                    .display()
                    .to_string(),
            ),
        };
        let mut chain: Vec<String> = Vec::new();
        if let Some(e) = edge {
            chain.push(format!("edge:{e}"));
        }
        // MMS is a male voice: never the stand-in for a female one.
        if req.mms && female != Some(true) {
            chain.push("mms".into());
        }
        chain.push("piper".into());
        let sample = if edge.is_some_and(|e| e.starts_with("fil-")) || (edge.is_none() && req.mms) {
            "Ito na ang bago kong boses. Ready na ako, sir."
        } else {
            "This is my new voice. Ready when you are."
        };
        // A bare `piper` chain is the front-end default: store none.
        let chain = (chain.len() > 1).then(|| chain.join(","));
        app.set_reply_voice(chain.clone(), piper, sample);
        let silent = app.voice_session().unavailable().map(str::to_string);
        Ok::<_, String>((chain, silent))
    })
    .await;
    match result {
        Ok(Ok((chain, silent))) => {
            Json(serde_json::json!({"tts_chain": chain, "silent": silent})).into_response()
        }
        Ok(Err(e)) => reject(&e),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "voice change failed").into_response(),
    }
}

#[derive(serde::Deserialize)]
struct StealthRequest {
    on: bool,
}

/// `POST /api/v1/stealth`: turn stealth mode on or off now (saved to config).
/// Quiet scan timing, a scrubbed web User-Agent and no on-disk audit/session
/// trail for the session. The response carries only the new state.
async fn set_stealth(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(req) = serde_json::from_str::<StealthRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let app = state.app.clone();
    let result = tokio::task::spawn_blocking(move || {
        let mut app = app.lock().map_err(|_| "app unavailable".to_string())?;
        crate::stealth::set(req.on);
        app.cfg.hacker.stealth = req.on;
        app.cfg.save();
        Ok::<_, String>(req.on)
    })
    .await;
    match result {
        Ok(Ok(on)) => Json(serde_json::json!({ "stealth": on })).into_response(),
        Ok(Err(e)) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "stealth change failed").into_response(),
    }
}

/// `GET /api/v1/system`: live CPU, memory, disk and network for the System
/// Monitor panel. The sampler thread starts on the first request and then
/// reads once a second; this only copies its latest history.
async fn system() -> Response {
    static MONITOR: std::sync::OnceLock<crate::sysmon::Monitor> = std::sync::OnceLock::new();
    let history = MONITOR
        .get_or_init(crate::sysmon::Monitor::spawn)
        .snapshot();
    let last = history.last();
    Json(serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "ready": last.is_some(),
        "cpu": last.map(|s| s.cpu),
        "mem_percent": last.map(|s| s.mem_percent()),
        "mem_used": last.map(|s| s.mem_used),
        "mem_total": last.map(|s| s.mem_total),
        "disk_percent": last.map(|s| s.disk_percent()),
        "disk_used": last.map(|s| s.disk_used),
        "disk_total": last.map(|s| s.disk_total),
        "net_rx": last.map(|s| s.net_rx),
        "net_tx": last.map(|s| s.net_tx),
        "history": { "cpu": history.cpu(40), "mem": history.mem(40), "net": history.net(40) },
    }))
    .into_response()
}

/// Launcher state folder (shared with `scripts/nova-launch.sh` and the Mac app).
fn launcher_state_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".local/state")))
        .map(|d| d.join("nova"))
}

/// Recently used workspaces, newest first, only those that still exist.
fn recent_workspaces() -> Vec<String> {
    let Some(file) = launcher_state_dir().map(|d| d.join("workspaces.json")) else {
        return Vec::new();
    };
    let list: Vec<String> = std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    list.into_iter()
        .filter(|p| std::path::Path::new(p).is_dir())
        .collect()
}

fn remember_workspace(path: &str) {
    let Some(dir) = launcher_state_dir() else {
        return;
    };
    let mut list = recent_workspaces();
    list.retain(|p| p != path);
    list.insert(0, path.to_string());
    list.truncate(12);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        dir.join("workspaces.json"),
        serde_json::to_string_pretty(&list).unwrap_or_default(),
    );
    // The desktop app opens this one next time.
    let _ = std::fs::write(dir.join("app-workspace"), path);
}

/// The folder that was open last. `Err` names it when it is gone.
pub fn last_workspace() -> Option<Result<PathBuf, String>> {
    last_workspace_in(&launcher_state_dir()?)
}

fn last_workspace_in(dir: &std::path::Path) -> Option<Result<PathBuf, String>> {
    let saved = std::fs::read_to_string(dir.join("app-workspace")).ok()?;
    let saved = saved.trim();
    if saved.is_empty() {
        return None;
    }
    let path = PathBuf::from(saved);
    // Listing it, not just finding it: macOS can refuse access to a folder.
    Some(match std::fs::read_dir(&path) {
        Ok(_) => Ok(path),
        Err(_) => Err(saved.to_string()),
    })
}

/// `GET /api/v1/workspace`: the folder the agent works in, and recent ones.
async fn workspace(State(state): State<AppState>) -> Response {
    let current = match state.app.lock() {
        Ok(app) => app.cwd().display().to_string(),
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let recent = tokio::task::spawn_blocking(recent_workspaces)
        .await
        .unwrap_or_default();
    let home = dirs::home_dir().map(|h| h.display().to_string());
    Json(serde_json::json!({"current": current, "recent": recent, "home": home})).into_response()
}

/// `POST /api/v1/workspace/pick`: the native folder chooser on this Mac.
/// Returns `{"path": null}` when cancelled.
async fn pick_workspace(headers: HeaderMap) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Some(mut chooser) = native_chooser(true) else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(serde_json::json!({"error": "type the folder path"})),
        )
            .into_response();
    };
    let picked = tokio::task::spawn_blocking(move || chooser.output()).await;
    match picked {
        Ok(Ok(out)) if out.status.success() => {
            let path = String::from_utf8_lossy(&out.stdout)
                .trim()
                .trim_end_matches('/')
                .to_string();
            Json(serde_json::json!({"path": if path.is_empty() { "/".to_string() } else { path }}))
                .into_response()
        }
        // Cancel (-128) or no permission: nothing picked.
        Ok(Ok(_)) => Json(serde_json::json!({"path": null})).into_response(),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "folder chooser failed").into_response(),
    }
}

/// The system file chooser: one folder, or several files. It prints one path
/// per line and exits non-zero when cancelled. macOS uses AppleScript; Linux
/// uses `zenity` when installed. `None` elsewhere: the UI asks for a typed path.
fn native_chooser(folder: bool) -> Option<std::process::Command> {
    if cfg!(target_os = "macos") {
        let script = if folder {
            "tell application \"System Events\"\nactivate\nset f to choose folder with prompt \"Choose the workspace folder for NOVA:\"\nend tell\nPOSIX path of f"
        } else {
            "tell application \"System Events\"\nactivate\nset fs to choose file with prompt \"Attach files for NOVA:\" with multiple selections allowed\nend tell\nset out to \"\"\nrepeat with f in fs\nset out to out & POSIX path of f & linefeed\nend repeat\nreturn out"
        };
        let mut c = std::process::Command::new("osascript");
        c.arg("-e").arg(script);
        return Some(c);
    }
    let zenity = which::which("zenity").ok()?;
    let mut c = std::process::Command::new(zenity);
    c.arg("--file-selection");
    if folder {
        c.args([
            "--directory",
            "--title=Choose the workspace folder for NOVA",
        ]);
    } else {
        c.args([
            "--multiple",
            "--separator=\n",
            "--title=Attach files for NOVA",
        ]);
    }
    Some(c)
}

/// Largest file the attach picker copies into the workspace.
const ATTACH_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Makes picked files readable by the agent, whose file tools are confined to
/// the workspace: a file already inside it is referenced where it is; any
/// other is copied to `attachments/` (never overwriting). Returns the
/// workspace-relative paths, and a reason for each file skipped.
fn attach_into(
    root: &std::path::Path,
    picked: &[std::path::PathBuf],
) -> (Vec<String>, Vec<String>) {
    let (mut files, mut skipped) = (Vec::new(), Vec::new());
    let Ok(root) = root.canonicalize() else {
        return (files, vec!["workspace not found".into()]);
    };
    for src in picked {
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let meta = match std::fs::metadata(src) {
            Ok(m) if m.is_file() => m,
            _ => {
                skipped.push(format!("{name}: not a regular file"));
                continue;
            }
        };
        let Ok(real) = src.canonicalize() else {
            skipped.push(format!("{name}: unreadable"));
            continue;
        };
        if let Ok(rel) = real.strip_prefix(&root) {
            files.push(rel.to_string_lossy().into_owned());
            continue;
        }
        if meta.len() > ATTACH_MAX_BYTES {
            skipped.push(format!("{name}: larger than 256 MB"));
            continue;
        }
        let dir = root.join("attachments");
        let path = std::path::Path::new(&name);
        let (stem, ext) = (
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path.extension()
                .map(|e| format!(".{}", e.to_string_lossy()))
                .unwrap_or_default(),
        );
        let copied = std::fs::create_dir_all(&dir)
            .map_err(|e| e.to_string())
            .and_then(|()| {
                (0..1000)
                    .map(|i| {
                        if i == 0 {
                            name.clone()
                        } else {
                            format!("{stem}-{i}{ext}")
                        }
                    })
                    .find(|n| !dir.join(n).exists())
                    .ok_or_else(|| "too many copies".to_string())
                    .and_then(|n| {
                        std::fs::copy(&real, dir.join(&n))
                            .map(|_| n)
                            .map_err(|e| e.to_string())
                    })
            });
        match copied {
            Ok(n) => files.push(format!("attachments/{n}")),
            Err(e) => skipped.push(format!("{name}: {e}")),
        }
    }
    (files, skipped)
}

/// `POST /api/v1/attach/pick`: the native file chooser (several files), then
/// [`attach_into`]. Returns `{"files": [], "skipped": []}`; empty when cancelled.
async fn pick_attachments(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Some(mut chooser) = native_chooser(false) else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(serde_json::json!({"error": "the file chooser needs macOS, or zenity on Linux"})),
        )
            .into_response();
    };
    let root = match state.app.lock() {
        Ok(app) => app.cwd().to_path_buf(),
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let result = tokio::task::spawn_blocking(move || {
        let out = chooser.output()?;
        // Cancel (-128) or no permission: nothing picked.
        let picked: Vec<std::path::PathBuf> = if out.status.success() {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| !l.is_empty())
                .map(Into::into)
                .collect()
        } else {
            Vec::new()
        };
        Ok::<_, std::io::Error>(attach_into(&root, &picked))
    })
    .await;
    match result {
        Ok(Ok((files, skipped))) => {
            Json(serde_json::json!({"files": files, "skipped": skipped})).into_response()
        }
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "file chooser failed").into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct TerminalRequest {
    command: String,
    /// The terminal's current folder; the workspace when absent or gone.
    #[serde(default)]
    cwd: Option<String>,
}

/// Longest command line the terminal accepts.
const TERMINAL_MAX_COMMAND: usize = 8 * 1024;

/// The shell script for one terminal command: stderr merged into stdout, then
/// a trailer `\n\x1e<exit code>\x1e<folder>\n` so the browser can keep the
/// prompt's folder (`cd`) and show the exit status.
fn terminal_script(command: &str) -> String {
    format!("exec 2>&1\n{command}\n__nova_status=$?\nprintf '\\n\\036%s\\036%s\\n' \"$__nova_status\" \"$PWD\"\n")
}

/// Ends a terminal command's whole process group (the shell and its children).
fn kill_process_group(pid: Option<u32>) {
    if let Some(pid) = pid {
        let _ = std::process::Command::new("kill")
            .args(["-TERM", "--", &format!("-{pid}")])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// `POST /api/v1/terminal`: runs one command in the user's login shell and
/// streams its output as plain text while it runs. Closing the request (the
/// Stop button, Ctrl+C, leaving the page) ends the command's process group.
/// No TTY: full-screen programs (vim, top) and prompts for input do not work.
async fn terminal_run(State(state): State<AppState>, headers: HeaderMap, body: String) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(req) = serde_json::from_str::<TerminalRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let command = req.command.trim();
    if command.is_empty() || command.len() > TERMINAL_MAX_COMMAND {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            "empty or too long command",
        )
            .into_response();
    }
    let root = match state.app.lock() {
        Ok(app) => app.cwd().to_path_buf(),
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "app unavailable").into_response(),
    };
    let cwd = req
        .cwd
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .unwrap_or(root);
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let spawned = tokio::process::Command::new(shell)
        .arg("-l")
        .arg("-c")
        .arg(terminal_script(command))
        .current_dir(&cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("shell failed: {e}"),
            )
                .into_response()
        }
    };
    let pid = child.id();
    let Some(mut stdout) = child.stdout.take() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "no output pipe").into_response();
    };
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(32);
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut buf = vec![0u8; 8192];
        loop {
            tokio::select! {
                read = stdout.read(&mut buf) => match read {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(Ok(buf[..n].to_vec())).await.is_err() {
                            kill_process_group(pid);
                            break;
                        }
                    }
                },
                () = tx.closed() => {
                    kill_process_group(pid);
                    break;
                }
            }
        }
        let _ = child.wait().await;
    });
    let stream =
        futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|c| (c, rx)) });
    Response::builder()
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .body(axum::body::Body::from_stream(stream))
        .map(IntoResponse::into_response)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[derive(Debug, Deserialize)]
struct WorkspaceRequest {
    path: String,
}

/// `POST /api/v1/workspace`: restarts this dashboard in another folder.
///
/// The workspace is fixed for a process (system prompt, tool roots, memory
/// attach), so switching starts a fresh `nova web` there on the same port and
/// this one exits. Refused while a task runs, so no work is cut off.
async fn switch_workspace(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(req) = serde_json::from_str::<WorkspaceRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "bad request").into_response();
    };
    let reject =
        |code: StatusCode, e: &str| (code, Json(serde_json::json!({"error": e}))).into_response();
    let raw = req.path.trim();
    let expanded = match raw.strip_prefix("~/").or((raw == "~").then_some("")) {
        Some(rest) => match dirs::home_dir() {
            Some(h) => h.join(rest),
            None => return reject(StatusCode::UNPROCESSABLE_ENTITY, "no home folder"),
        },
        None => PathBuf::from(raw),
    };
    if !expanded.is_absolute() {
        return reject(
            StatusCode::UNPROCESSABLE_ENTITY,
            "use a full folder path (or ~/…)",
        );
    }
    let Ok(target) = expanded.canonicalize() else {
        return reject(StatusCode::UNPROCESSABLE_ENTITY, "folder not found");
    };
    if !target.is_dir() {
        return reject(StatusCode::UNPROCESSABLE_ENTITY, "not a folder");
    }
    match state.app.lock() {
        Ok(app) if app.is_busy() => {
            return reject(
                StatusCode::CONFLICT,
                "a task is running: stop it or wait, then switch",
            );
        }
        Ok(app) if app.cwd().canonicalize().is_ok_and(|c| c == target) => {
            return Json(
                serde_json::json!({"path": target.display().to_string(), "restarting": false}),
            )
            .into_response();
        }
        Ok(_) => {}
        Err(_) => return reject(StatusCode::SERVICE_UNAVAILABLE, "app unavailable"),
    }
    let Ok(exe) = std::env::current_exe() else {
        return reject(
            StatusCode::INTERNAL_SERVER_ERROR,
            "cannot find the nova binary",
        );
    };
    let path = target.display().to_string();
    remember_workspace(&path);
    let log = launcher_state_dir().map(|d| d.join(format!("web-{}.log", state.port)));
    // `nova desktop` serves its own window: relaunch the window too, or the app
    // closes and a windowless `nova web` is left behind.
    let desktop = std::env::args().skip(1).any(|a| a == "desktop");
    let mode = if desktop { "desktop" } else { "web" };
    // The child waits for this process to free the port, then becomes the server.
    let mut cmd = std::process::Command::new("/bin/sh");
    cmd.arg("-c")
        .arg("sleep 1; exec \"$0\" \"$1\"")
        .arg(&exe)
        .arg(mode)
        .current_dir(&target)
        .env("NOVA_WEB_PORT", state.port.to_string())
        .env("NOVA_WEB_ASSET_ROOT", &state.assets)
        .stdin(std::process::Stdio::null());
    match log.and_then(|l| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(l)
            .ok()
    }) {
        Some(f) => {
            let err = f
                .try_clone()
                .map(std::process::Stdio::from)
                .unwrap_or_else(|_| std::process::Stdio::null());
            cmd.stdout(f).stderr(err);
        }
        None => {
            cmd.stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0); // outlives this process and its terminal
    }
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return reject(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("restart failed: {e}"),
            )
        }
    };
    // The restarted server runs in the background: `nova-launch -p PORT stop` finds it here.
    // A desktop window picks its own port and ends with its window: no pidfile.
    if let Some(pidfile) = launcher_state_dir()
        .filter(|_| !desktop)
        .map(|d| d.join(format!("web-{}.pid", state.port)))
    {
        let _ = std::fs::write(pidfile, child.id().to_string());
    }
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        std::process::exit(0);
    });
    Json(serde_json::json!({"path": path, "restarting": true})).into_response()
}

/// Document files the Documents page lists: what `read_document` reads, plus
/// images (OCR).
const DOCUMENT_EXTS: &[&str] = &[
    "pdf", "docx", "docm", "odt", "rtf", "xlsx", "xlsm", "ods", "csv", "tsv", "md", "markdown",
    "txt", "json", "html", "htm", "png", "jpg", "jpeg", "tif", "tiff", "webp",
];
const DOCUMENTS_MAX: usize = 500;
const DOCUMENTS_DEPTH: usize = 4;

/// Every document under `root` (relative paths, newest first), bounded in
/// depth and count. Hidden entries and build/dependency folders are skipped;
/// symlinks are never followed.
fn document_listing(root: &std::path::Path) -> serde_json::Value {
    const SKIP: &[&str] = &[
        "node_modules",
        "target",
        "dist",
        "build",
        "__pycache__",
        "venv",
    ];
    let mut docs: Vec<(u64, String, String, u64)> = Vec::new();
    let mut truncated = false;
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if meta.is_dir() {
                if depth + 1 < DOCUMENTS_DEPTH && !SKIP.contains(&name.as_str()) {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if !DOCUMENT_EXTS.contains(&ext.as_str()) {
                continue;
            }
            if docs.len() >= DOCUMENTS_MAX {
                truncated = true;
                break;
            }
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            let modified = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            docs.push((modified, rel, ext, meta.len()));
        }
    }
    docs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    serde_json::json!({
        "root": root.display().to_string(),
        "truncated": truncated,
        "documents": docs.into_iter().map(|(modified, path, ext, size)| {
            let name = path.rsplit('/').next().unwrap_or(&path).to_string();
            serde_json::json!({"path": path, "name": name, "ext": ext, "size": size, "modified": modified})
        }).collect::<Vec<_>>(),
    })
}

/// `GET /api/v1/documents`: the workspace's documents for the Documents page.
async fn documents(State(state): State<AppState>) -> Response {
    let root = match state.app.lock() {
        Ok(app) => app.cwd().to_path_buf(),
        Err(_) => return json_error(StatusCode::SERVICE_UNAVAILABLE, "app unavailable"),
    };
    match tokio::task::spawn_blocking(move || document_listing(&root)).await {
        Ok(v) => Json(v).into_response(),
        Err(_) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not list documents",
        ),
    }
}

/// Reply timing and token rate for the AI Engine panel, from the finished
/// assistant entries of this conversation (oldest first, at most `last`).
fn engine_insights(app: &App, last: usize) -> serde_json::Value {
    let replies: Vec<(f64, Option<u32>, bool)> = app
        .entries
        .iter()
        .filter(|e| e.role == crate::app::EntryRole::Assistant)
        .filter_map(|e| {
            let secs = e.elapsed?.as_secs_f64();
            Some((
                secs,
                e.usage.as_ref().map(|u| u.completion_tokens),
                e.error.is_some(),
            ))
        })
        .collect();
    let recent = &replies[replies.len().saturating_sub(last)..];
    let ok: Vec<&(f64, Option<u32>, bool)> = replies.iter().filter(|r| !r.2).collect();
    let avg = (!ok.is_empty()).then(|| ok.iter().map(|r| r.0).sum::<f64>() / ok.len() as f64);
    let last_reply = replies.last();
    let rate =
        |r: &(f64, Option<u32>, bool)| r.1.filter(|_| r.0 > 0.05).map(|t| f64::from(t) / r.0);
    serde_json::json!({
        "provider": app.provider_label(),
        "model": app.model_label(),
        "offline": app.cfg.offline,
        "busy": app.is_busy(),
        "turns": app.turn_count(),
        "replies": replies.len(),
        "errors": replies.iter().filter(|r| r.2).count(),
        "last_secs": last_reply.map(|r| r.0),
        "last_tokens": last_reply.and_then(|r| r.1),
        "last_tokens_per_sec": last_reply.and_then(rate),
        "last_error": last_reply.is_some_and(|r| r.2),
        "avg_secs": avg,
        "history": recent.iter().map(|r| serde_json::json!({"secs": r.0, "error": r.2})).collect::<Vec<_>>(),
    })
}

/// `GET /api/v1/insights`: the AI Engine and Privacy Shield panels. Counts and
/// settings only: no conversation text, no PII, no key.
async fn insights(State(state): State<AppState>) -> Response {
    let Ok(app) = state.app.lock() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "app unavailable");
    };
    let remote = !crate::agent::pii::is_loopback_url(&app.cfg.base_url);
    let pii = crate::agent::pii::stats();
    let privacy = serde_json::json!({
        "pii_redaction": app.cfg.pii_redaction,
        "remote_model": remote,
        // Masking only runs when the model is remote and the setting is on.
        "masking_active": app.cfg.pii_redaction && remote,
        "custom_terms": app.cfg.pii_terms.len(),
        "requests": pii.requests,
        "masked_requests": pii.masked_requests,
        "protected": pii.protected,
        "kinds": pii.kinds.iter().map(|(k, n)| serde_json::json!({"kind": k, "count": n})).collect::<Vec<_>>(),
        "dashboard_loopback_only": !state.web.allow_lan,
        "token_required": state.web.token.is_some(),
        "api_key_set": app.cfg.api_key.as_deref().is_some_and(|k| !k.is_empty()),
    });
    let engine = engine_insights(&app, 12);
    drop(app);
    Json(serde_json::json!({"engine": engine, "privacy": privacy})).into_response()
}

/// Rows per overview list.
const OVERVIEW_ROWS: usize = 60;

/// Top level of the workspace: dirs first, then files, newest first.
fn workspace_listing(root: &std::path::Path) -> serde_json::Value {
    let mut rows: Vec<(bool, u64, String, u64)> = std::fs::read_dir(root)
        .map(|it| {
            it.filter_map(Result::ok)
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    // symlink_metadata: a link is listed, never followed.
                    let meta = e.path().symlink_metadata().ok()?;
                    let modified = meta
                        .modified()
                        .ok()
                        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    Some((meta.is_dir(), modified, name, meta.len()))
                })
                .collect()
        })
        .unwrap_or_default();
    let total = rows.len();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    rows.truncate(OVERVIEW_ROWS);
    serde_json::json!({
        "root": root.display().to_string(),
        "total": total,
        "entries": rows.into_iter().map(|(dir, modified, name, size)| serde_json::json!({
            "name": clamp_chars(&name, 120),
            "dir": dir,
            "size": size,
            "modified": modified,
        })).collect::<Vec<_>>(),
    })
}

/// Memory totals and the most recent records, through the policy gate.
fn memory_overview(engine: Option<&crate::memory::MemoryEngine>) -> serde_json::Value {
    let Some(engine) = engine else {
        return serde_json::json!({"attached": false});
    };
    let policy = engine.policy();
    if !policy.enabled
        || policy
            .authorize(
                crate::memory::policy::MemoryOp::Read,
                12,
                Default::default(),
                false,
            )
            .is_err()
    {
        return serde_json::json!({"attached": true, "enabled": false});
    }
    let total = engine.stats().map(|s| s.total).unwrap_or(0);
    let recent = engine
        .recent(12)
        .map(|l| {
            l.items
                .into_iter()
                .map(|h| {
                    let r = h.record;
                    serde_json::json!({
                        "id": r.id,
                        "category": r.category.as_str(),
                        "text": clamp_chars(r.summary.as_deref().unwrap_or(&r.content), 200),
                        "tags": r.tags,
                        "updated_at": r.updated_at,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    serde_json::json!({"attached": true, "enabled": true, "total": total, "recent": recent})
}

async fn conversations(Query(q): Query<ListQuery>) -> Response {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let query = q.q.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let found = tokio::task::spawn_blocking(move || {
        let metas = crate::session::list();
        match query {
            // One hit per session; keep the list's order and fields, plus the snippet.
            Some(query) => {
                let hits = crate::session::search_saved(&query, limit);
                metas
                    .into_iter()
                    .filter_map(|m| {
                        let hit = hits.iter().find(|h| h.path == m.path)?;
                        Some((m, Some(hit.snippet.clone())))
                    })
                    .take(limit)
                    .collect::<Vec<_>>()
            }
            None => metas.into_iter().take(limit).map(|m| (m, None)).collect(),
        }
    })
    .await
    .unwrap_or_default();
    Json(serde_json::json!({
        "conversations": found.iter().map(|(m, snippet)| serde_json::json!({
            "snippet": snippet,
            "id": m.id,
            "path": m.path,
            "updated": m.updated,
            "label": m.label,
            "turns": m.turns,
            "preview": m.preview,
            "workspace": m.workspace,
        })).collect::<Vec<_>>(),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct SessionPick {
    id: Option<String>,
    #[serde(default)]
    all: bool,
}

fn json_error(code: StatusCode, message: &str) -> Response {
    (code, Json(serde_json::json!({ "error": message }))).into_response()
}

/// The snapshot every browser re-syncs to after the conversation is swapped
/// (resume) or cleared (delete): what the App holds now, marked as sent.
/// Broadcast it after the App lock is released, as `SessionNew` does.
fn resync_frame(state: &AppState, app: &App) -> Option<String> {
    let mut proj = state.proj.lock().ok()?;
    *proj = Projection {
        voice: std::mem::take(&mut proj.voice),
        voice_level: proj.voice_level,
        ..Projection::default()
    };
    proj.prime(app);
    Some(encode("transcript.snapshot", "", snapshot(app, &proj)))
}

/// `POST /api/v1/conversations/resume {"id"}`: saves the current chat, then
/// continues the saved one (transcript and the model's context).
async fn resume_conversation(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Some(path) = serde_json::from_str::<SessionPick>(&body)
        .ok()
        .and_then(|p| p.id)
        .and_then(|id| crate::session::file_for(&id))
    else {
        return json_error(StatusCode::NOT_FOUND, "that session no longer exists");
    };
    let load_path = path.clone();
    let stored = match tokio::task::spawn_blocking(move || crate::session::load(&load_path)).await {
        Ok(Ok(stored)) => stored,
        _ => {
            return json_error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "that session file could not be read",
            )
        }
    };
    let Ok(mut app) = state.app.lock() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "app unavailable");
    };
    if app.is_busy() {
        return json_error(
            StatusCode::CONFLICT,
            "NOVA is working; stop it or wait before switching sessions",
        );
    }
    app.resume_stored_session(path, stored);
    let turns = app.turn_count();
    let frame = resync_frame(&state, &app);
    drop(app);
    if let Some(frame) = frame {
        broadcast(&state, frame);
    }
    Json(serde_json::json!({ "resumed": true, "turns": turns })).into_response()
}

/// `DELETE /api/v1/conversations {"id"}` deletes one saved session,
/// `{"all": true}` every one. Deleting the session on screen also clears it.
async fn delete_conversations(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !same_site_json(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let Ok(pick) = serde_json::from_str::<SessionPick>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "bad request");
    };
    let target = match (&pick.id, pick.all) {
        (Some(id), false) => match crate::session::file_for(id) {
            Some(path) => Some(path),
            None => return json_error(StatusCode::NOT_FOUND, "that session no longer exists"),
        },
        (None, true) => None,
        _ => return json_error(StatusCode::BAD_REQUEST, "give either an id or all: true"),
    };
    {
        let Ok(app) = state.app.lock() else {
            return json_error(StatusCode::SERVICE_UNAVAILABLE, "app unavailable");
        };
        if app.is_busy() && app.is_active_session(target.as_deref()) {
            return json_error(
                StatusCode::CONFLICT,
                "NOVA is working on this session; stop it or wait first",
            );
        }
    }
    let file = target.clone();
    let removed = tokio::task::spawn_blocking(move || match &file {
        Some(path) => std::fs::remove_file(path).map(|()| 1),
        None => crate::session::delete_all(),
    })
    .await;
    let removed = match removed {
        Ok(Ok(n)) => n,
        _ => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not delete the session files",
            )
        }
    };
    let Ok(mut app) = state.app.lock() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "app unavailable");
    };
    let frame = (app.is_active_session(target.as_deref()) && !app.is_busy()).then(|| {
        app.forget_session(target.as_deref());
        resync_frame(&state, &app)
    });
    drop(app);
    if let Some(Some(frame)) = frame {
        broadcast(&state, frame);
    }
    Json(serde_json::json!({ "removed": removed })).into_response()
}

/// SPA fallback: serves index.html for any path no route claimed, so a
/// browser refresh on a deep link (`/settings`) does not 404. Real assets and
/// the API routes are matched before this.
///
/// The asset root is read from the environment at request time rather than
/// state, because the fallback is attached to a state-free router.
async fn spa_fallback(State(state): State<AppState>, uri: axum::http::Uri) -> Response {
    // The root `run` was given (`[web] asset_root`, else `web/dist`): ignoring it
    // here is what kept serving the old `assets/gui` page instead of the app.
    let root = state.assets.clone();
    // A request naming a file that exists under the asset root is served as
    // that asset, with its real content type. This is what makes `/assets/*`
    // work: `fallback` sees every unmatched path, and here it decides whether
    // that path is a file or a browser route.
    let requested = uri.path().trim_start_matches('/');
    // Never resolve a path that climbs out of the asset root.
    if requested.split('/').any(|part| part == "..") {
        return (StatusCode::NOT_FOUND, "asset not found").into_response();
    }
    let is_file_request = requested
        .rsplit('/')
        .next()
        .is_some_and(|name| name.contains('.') && !name.is_empty());
    if is_file_request {
        let file = root.join(requested);
        if file.is_file() {
            if let Ok(body) = tokio::fs::read(&file).await {
                // Vite names `assets/*` by content hash: a changed file gets a new
                // name, so the browser may keep these forever.
                let cache = if requested.starts_with("assets/") {
                    "public, max-age=31536000, immutable"
                } else {
                    "no-cache"
                };
                return Response::builder()
                    .header("content-type", content_type_for(requested))
                    .header("cache-control", cache)
                    .body(body.into())
                    .unwrap();
            }
        }
        // A file-shaped request that does not exist: a real 404 is correct.
        return (StatusCode::NOT_FOUND, "asset not found").into_response();
    }
    // Anything else is a browser route: serve the app shell.
    let index = root.join("index.html");
    match tokio::fs::read_to_string(&index).await {
        Ok(html) => Response::builder()
            .header("content-type", "text/html; charset=utf-8")
            // Always revalidated, so a rebuilt dashboard loads its new assets.
            .header("cache-control", "no-cache")
            .body(html.into())
            .unwrap(),
        Err(_) => {
            let msg = format!(
                "index.html not found at {}. Build the frontend (web/) or set [web] asset_root.",
                index.display()
            );
            (StatusCode::NOT_FOUND, msg).into_response()
        }
    }
}

/// Content type for a filename's extension. Unknown extensions are served as
/// `application/octet-stream`, which the browser downloads rather than runs.
fn content_type_for(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("html") => "text/html; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// WebSocket upgrade handler: checks Origin and token before upgrading.
async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Query(q): Query<WsQuery>,
    headers: HeaderMap,
) -> Response {
    // Origin check: a WebSocket is not subject to browser CORS, so a hostile
    // page on the machine could otherwise drive the agent. Accept loopback
    // origins always; reject non-loopback ones unless a token is configured and
    // supplied (LAN access is an explicit opt-in with authentication).
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let origin_loopback = origin.is_empty() || origin_starts_with_loopback(origin);
    if !origin_loopback
        && (state.web.token.is_none() || !token_ok(&state, q.token.as_deref(), &headers))
    {
        return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    let upgrade = if !token_ok(&state, q.token.as_deref(), &headers) {
        return (StatusCode::UNAUTHORIZED, "token required").into_response();
    } else if !state.web.allow_lan && !state.web.is_loopback() {
        // Refuse a non-loopback bind that the config did not authorize.
        return (StatusCode::FORBIDDEN, "lan access disabled").into_response();
    } else {
        // Origin accepted (loopback, or a LAN bind with a valid token).
        ws
    };
    upgrade.on_upgrade(move |socket| handle_socket(socket, state))
}

/// Whether the `Origin` header names a loopback origin.
fn origin_starts_with_loopback(origin: &str) -> bool {
    let rest = origin
        .trim()
        .trim_end_matches('/')
        .strip_prefix("http://")
        .or_else(|| origin.trim().trim_end_matches('/').strip_prefix("https://"))
        .unwrap_or("");
    let host = rest.split(':').next().unwrap_or("");
    host == "localhost" || host == "127.0.0.1" || host == "[::1]"
}

/// Token check: `Authorization: Bearer <token>` on HTTP routes, `?token=` on
/// the upgrade (a browser client cannot set upgrade headers). No configured
/// token means no token is required — the loopback bind is the control.
fn token_ok(state: &AppState, query_token: Option<&str>, headers: &HeaderMap) -> bool {
    let Some(expected) = &state.web.token else {
        return true;
    };
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        });
    query_token == Some(expected.as_str()) || bearer == Some(expected.as_str())
}

/// Caps and lightly sanitizes tool text before it reaches the browser.
///
/// The model and the tools are untrusted data sources: a tool `detail` can
/// carry a whole command line, an SSH `host:command`, a URL, or raw stderr.
/// This bounds the length and drops control characters. It does **not**
/// redact secrets — the agent never puts keys in tool events — and it never
/// forwards `preview` (file content) or `Snapshot` bytes.
/// Multi-line tool text (a command's output, a call preview) for the browser:
/// ANSI escapes removed, newlines and tabs kept, other controls blanked, and
/// at most `MAX_FRAME_CHARS`, keeping the end (the latest output).
fn safe_tool_block(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                // CSI `ESC [ ... final` or a two-char escape: drop it whole.
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\n' | '\t' => out.push(c),
            '\r' => {}
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    let excess = out.chars().count().saturating_sub(MAX_FRAME_CHARS);
    if excess > 0 {
        out = out.chars().skip(excess).collect();
    }
    out
}

fn safe_tool_text(text: &str) -> String {
    let mut out: String = text
        .chars()
        .take(TOOL_TEXT_MAX)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if out.len() > MAX_FRAME_CHARS {
        out.truncate(MAX_FRAME_CHARS);
    }
    out.trim().to_string()
}

/// One WebSocket connection.
///
/// Exactly one connection drives the `App` (the R1 rule from the audit): this
/// task owns `pump_engine`, voice polling, the ping timer and the client
/// receive loop. It broadcasts every event to *all* connected clients through
/// their own queues, so a second browser reads the same stream without
/// stealing the engine receiver.
async fn handle_socket(socket: WebSocket, state: AppState) {
    let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
    let session_id = format!("s_{}", fast_id());
    // Every connection owns one entry in the broadcast list, removed on close,
    // so a dead browser cannot make the pump spend work on a closed queue.
    if let Ok(mut clients) = state.clients.lock() {
        clients.push(ClientSink {
            tx: out_tx.clone(),
            session_id: session_id.clone(),
        });
    }

    // Writer task: drains this connection's queue to the socket. Splitting
    // keeps the read half in this task; the writer owns the write half only.
    let (mut writer, mut reader) = socket.split();
    let writer = tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            if writer.send(frame).await.is_err() {
                break;
            }
        }
        let _ = writer.close().await;
    });

    // Session banner so the client learns its ids and can correlate events.
    let _ = out_tx.send(Message::Text(encode(
        "session.ready",
        &session_id,
        serde_json::json!({"protocol_version": PROTOCOL_VERSION, "session_id": session_id}),
    )));

    // Catch-up: the recent conversation, cut at exactly what the pump has
    // broadcast, so a reload or second tab sees the same transcript.
    let snapshot = match (state.app.lock(), state.proj.lock()) {
        (Ok(mut app), Ok(proj)) => {
            // Each open of the dashboard greets ("Good evening"); the
            // cooldown inside `greet` absorbs reloads and extra tabs.
            app.greet();
            Some((snapshot(&app, &proj), questions_frame(&questions(&app))))
        }
        _ => None,
    };
    if let Some((payload, questions)) = snapshot {
        let _ = out_tx.send(Message::Text(encode(
            "transcript.snapshot",
            &session_id,
            payload,
        )));
        let _ = out_tx.send(Message::Text(questions));
    }

    let mut pinger = tokio::time::interval(PING_INTERVAL);

    loop {
        tokio::select! {
            // Keepalive: a browser that stops answering shows up as a failed
            // send in the writer task, which ends this loop.
            _ = pinger.tick() => {
                let _ = out_tx.send(Message::Ping(Vec::new()));
            }
            msg = reader.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        handle_client_text(&state, &out_tx, &session_id, &text).await;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
        }
    }

    writer.abort();
    // Unregister this connection by id, so the registry only holds live sinks.
    if let Ok(mut clients) = state.clients.lock() {
        clients.retain(|c| c.session_id() != session_id && !c.tx.is_closed());
    }
}

/// Broadcasts a pre-encoded frame to every registered client.
///
/// The frame is wrapped once and cloned per client. A client whose queue is
/// closed (its socket already ended) is dropped from the list here, so a
/// reconnect storm cannot accumulate sinks.
fn broadcast(state: &AppState, frame: String) {
    let poisoned = if let Ok(mut clients) = state.clients.lock() {
        let text = Message::Text(frame);
        clients.retain(|c| c.tx.send(text.clone()).is_ok());
        false
    } else {
        true
    };
    if poisoned {
        // Poisoned registry: nothing can be broadcast; the pump exits on the
        // next tick when its own lock fails.
        eprintln!("nova web: client registry poisoned");
    }
}

/// Encodes one envelope with a shared sequence number.
fn encode(kind: &str, session_id: &str, payload: serde_json::Value) -> String {
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    serde_json::to_string(&Envelope {
        protocol_version: PROTOCOL_VERSION,
        kind: kind.to_string(),
        seq,
        session_id: session_id.to_string(),
        ts: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        payload,
    })
    .expect("envelope serializes")
}

/// Cheap unique-ish id for a session label.
fn fast_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}")
}

/// Handles one text frame from the client.
async fn handle_client_text(
    state: &AppState,
    out_tx: &tokio::sync::mpsc::UnboundedSender<Message>,
    session_id: &str,
    text: &str,
) {
    let parsed: std::result::Result<ClientMsg, _> = serde_json::from_str(text);
    let msg = match parsed {
        Ok(m) => m,
        Err(_) => {
            // The shape is wrong: report it structurally rather than echoing
            // the parser text (which would disclose the expected form).
            let _ = out_tx.send(Message::Text(encode(
                "assistant.error",
                session_id,
                serde_json::json!({"message": "bad message", "code": "bad_request"}),
            )));
            return;
        }
    };
    // Correlate: the client's request id is echoed on the acknowledgement it
    // triggers, so a browser can match a reply to its ask. A client declaring
    // a newer protocol version is refused rather than misinterpreted.
    let request_id = request_id_of(&msg);
    if !envelope_version_supported(&msg) {
        let _ = out_tx.send(Message::Text(encode(
            "assistant.error",
            session_id,
            serde_json::json!({"message": "unsupported protocol version", "code": "bad_version"}),
        )));
        return;
    }
    // A reconnecting client that carries its previous session id is told the
    // server accepted it, so its replay window (the `seq` range) stays valid.
    if let Some(rejoin) = envelope_session_id(&msg) {
        if !rejoin.trim().is_empty() && rejoin != session_id {
            let _ = out_tx.send(Message::Text(encode(
                "session.resumed",
                session_id,
                serde_json::json!({"previous_session_id": rejoin}),
            )));
        }
    }

    // Normalize both wire forms into one action.
    match legacy_action(msg) {
        Action::Chat(text) => {
            let mut app = match state.app.lock() {
                Ok(a) => a,
                Err(_) => return,
            };
            let queued = app.is_busy();
            // Typed in the dashboard: spoken back when "speak replies" is on.
            app.submit_prompt(&text, true);
            drop(app);
            let _ = out_tx.send(Message::Text(encode(
                "task.progress",
                session_id,
                serde_json::json!({
                    "state": if queued {"queued"} else {"accepted"},
                    "request_id": request_id,
                }),
            )));
            if queued {
                let _ = out_tx.send(Message::Text(encode(
                    "toast",
                    session_id,
                    serde_json::json!({"message": "queued: runs after the current turn", "kind": "info"}),
                )));
            }
        }
        Action::Interrupt => {
            let mut app = match state.app.lock() {
                Ok(a) => a,
                Err(_) => return,
            };
            app.interrupt();
            // Stop also silences a reply still being read aloud.
            app.voice_session_mut().stop_speaking();
            let _ = out_tx.send(Message::Text(encode(
                "assistant.state",
                session_id,
                serde_json::json!({"state": "interrupted", "request_id": request_id}),
            )));
        }
        Action::VoiceToggle => {
            let mut app = match state.app.lock() {
                Ok(a) => a,
                Err(_) => return,
            };
            if let Some(msg) = app.voice_session_mut().toggle() {
                let _ = out_tx.send(Message::Text(encode(
                    "toast",
                    session_id,
                    serde_json::json!({"message": msg, "kind": "info"}),
                )));
            }
        }
        Action::VoiceSpeak(on) => {
            let mut app = match state.app.lock() {
                Ok(a) => a,
                Err(_) => return,
            };
            app.voice_session_mut().set_speak_replies(on);
            let _ = out_tx.send(Message::Text(encode(
                "toast",
                session_id,
                serde_json::json!({"message": if on {"voice replies on"} else {"voice replies muted"}, "kind": "info"}),
            )));
        }
        Action::VoiceStatus => {
            let app = match state.app.lock() {
                Ok(a) => a,
                Err(_) => return,
            };
            let (label, level) = voice_label_level(&app);
            drop(app);
            let _ = out_tx.send(Message::Text(encode(
                "voice_state",
                session_id,
                serde_json::json!({"state": label, "level": level}),
            )));
        }
        Action::VoiceChatClear => {
            let mut app = match state.app.lock() {
                Ok(a) => a,
                Err(_) => return,
            };
            app.voice_chat.clear();
        }
        Action::SessionNew => {
            // Saves the current conversation (it stays in Recent sessions),
            // then starts empty: the same path as `/new` in the TUI.
            let frame = {
                let mut app = match state.app.lock() {
                    Ok(a) => a,
                    Err(_) => return,
                };
                if app.is_busy() {
                    let _ = out_tx.send(Message::Text(encode(
                        "assistant.error",
                        session_id,
                        serde_json::json!({"message": "NOVA is working; stop it or wait before starting a new session", "code": "busy"}),
                    )));
                    return;
                }
                app.new_session();
                let Ok(mut proj) = state.proj.lock() else {
                    return;
                };
                // Nothing of the old conversation is "sent" any more.
                *proj = Projection {
                    questions: std::mem::take(&mut proj.questions),
                    busy: proj.busy,
                    voice: std::mem::take(&mut proj.voice),
                    voice_level: proj.voice_level,
                    ..Projection::default()
                };
                encode("transcript.snapshot", "", snapshot(&app, &proj))
            };
            // Every open tab clears, not just the one that asked.
            broadcast(state, frame);
        }
        Action::Answer { id, allow, all } => {
            let Ok(app) = state.app.lock() else { return };
            if let Some(approvals) = &app.approvals {
                approvals.answer(&id, allow);
                if allow && all {
                    approvals.allow_all();
                }
            }
        }
        Action::None => {}
    }
}

/// The client's request id, when one was supplied (either wire form).
fn request_id_of(msg: &ClientMsg) -> Option<String> {
    match msg {
        ClientMsg::Envelope(e) => e.request_id.clone(),
        ClientMsg::Legacy(_) => None,
    }
}

/// True when the envelope asks to join (or rejoin) a session the server already
/// knows. A client reconnecting after a refresh can carry its old session id so
/// its frame history stays recognizable.
fn envelope_session_id(msg: &ClientMsg) -> Option<String> {
    match msg {
        ClientMsg::Envelope(e) => e.session_id.clone(),
        ClientMsg::Legacy(_) => None,
    }
}

/// True when an envelope declares a protocol version this server speaks.
///
/// A newer client's `protocol_version` is answered with an error rather than
/// silently misinterpreted, so a stale browser cannot drive the agent with
/// payloads it does not understand.
fn envelope_version_supported(msg: &ClientMsg) -> bool {
    match msg {
        ClientMsg::Envelope(e) => e.protocol_version <= PROTOCOL_VERSION,
        ClientMsg::Legacy(_) => true,
    }
}

/// One normalized client action, either wire form.
enum Action {
    Chat(String),
    Interrupt,
    VoiceToggle,
    VoiceSpeak(bool),
    VoiceStatus,
    VoiceChatClear,
    SessionNew,
    /// The owner's yes or no to one waiting question.
    Answer {
        id: String,
        allow: bool,
        all: bool,
    },
    None,
}

fn legacy_action(msg: ClientMsg) -> Action {
    match msg {
        ClientMsg::Envelope(e) => match e.kind.as_str() {
            "message.send" | "chat" => {
                let text = e
                    .payload
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if text.is_empty() {
                    Action::None
                } else {
                    Action::Chat(text)
                }
            }
            "response.interrupt" | "interrupt" => Action::Interrupt,
            "voice.start" | "voice.stop" | "voice_toggle" => Action::VoiceToggle,
            "voice.speak" => Action::VoiceSpeak(
                e.payload
                    .get("on")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
            ),
            "voice_status" => Action::VoiceStatus,
            "voice_chat_clear" => Action::VoiceChatClear,
            "session.new" => Action::SessionNew,
            "permission.answer" => Action::Answer {
                id: e
                    .payload
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                // Only a literal `true` is a yes.
                allow: e.payload.get("allow") == Some(&serde_json::Value::Bool(true)),
                all: e.payload.get("all").and_then(|v| v.as_bool()) == Some(true),
            },
            _ => Action::None,
        },
        ClientMsg::Legacy(l) => match l {
            LegacyMsg::Chat { text } => Action::Chat(text),
            LegacyMsg::VoiceToggle => Action::VoiceToggle,
            LegacyMsg::VoiceSpeak { on } => Action::VoiceSpeak(on),
            LegacyMsg::VoiceStatus => Action::VoiceStatus,
            LegacyMsg::VoiceChatClear => Action::VoiceChatClear,
            LegacyMsg::Interrupt => Action::Interrupt,
        },
    }
}

/// Voice state as `(label, level)` for the wire.
fn voice_label_level(app: &App) -> (&'static str, f32) {
    match app.voice_session().state() {
        VoiceState::Idle => ("idle", 0.0),
        VoiceState::Listening { level } => ("listening", level),
        VoiceState::Transcribing => ("transcribing", 0.0),
        VoiceState::Speaking => ("speaking", app.voice_session().speech_level()),
    }
}

/// How many recent entries a joining browser receives.
const SNAPSHOT_ENTRIES: usize = 40;

/// What the pump has already broadcast. One instance for the whole server.
#[derive(Default)]
struct Projection {
    /// Ids of the owner questions already sent.
    questions: Vec<String>,
    busy: bool,
    voice: String,
    voice_level: u32,
    /// Index of the assistant entry being streamed; a new index is a new turn.
    turn: Option<usize>,
    /// Bytes of that entry's text already sent. Always a char boundary: the
    /// text only grows by appends, and this is a previous `len()` of it.
    sent: usize,
    /// Tool rows announced as started / as finished.
    tools_started: usize,
    tools_done: Vec<bool>,
    /// Live output already sent per tool row (its length), for `tool.output`.
    tools_output: Vec<usize>,
    error_sent: bool,
    completed: bool,
}

impl Projection {
    /// Marks everything the App holds now as already sent.
    fn prime(&mut self, app: &App) {
        self.busy = app.is_busy();
        self.turn = last_assistant(app);
        if let Some(entry) = self.turn.and_then(|i| app.entries.get(i)) {
            self.sent = entry.text.len();
            self.tools_started = entry.tools.len();
            self.tools_done = entry.tools.iter().map(|r| !r.running).collect();
            self.tools_output = entry
                .tools
                .iter()
                .map(|r| r.output.as_ref().map_or(0, String::len))
                .collect();
            self.error_sent = entry.error.is_some();
            self.completed = !matches!(entry.phase, crate::app::Phase::Streaming);
        }
    }
}

fn last_assistant(app: &App) -> Option<usize> {
    app.entries
        .iter()
        .rposition(|e| matches!(e.role, crate::app::EntryRole::Assistant))
}

/// Cuts `text` to at most `max` chars, on a char boundary.
fn clamp_chars(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// The single engine pump: drives the App and the voice session, and
/// broadcasts what changed to every connected browser.
async fn pump(state: AppState) {
    let mut ticker = tokio::time::interval(PUMP_INTERVAL);
    loop {
        ticker.tick().await;
        let frames = {
            let (Ok(mut app), Ok(mut proj)) = (state.app.lock(), state.proj.lock()) else {
                return;
            };
            app.pump_engine();
            // Stop (Esc) escalates to a force stop like the TUI's, so a stuck
            // tool's process is killed instead of the turn hanging.
            app.escalate_interrupt();
            let mut frames = drain_voice(&mut app);
            // Voice may have just started a turn: project after it.
            frames.extend(project(&app, &mut proj));
            frames
        };
        for frame in frames {
            broadcast(&state, frame);
        }
    }
}

/// Projects App state into wire events: only what changed since last time.
///
/// Reasoning is intentionally not projected.
fn project(app: &App, proj: &mut Projection) -> Vec<String> {
    let mut out = Vec::new();
    let busy = app.is_busy();
    if busy != proj.busy {
        proj.busy = busy;
        out.push(encode(
            "assistant.state",
            "",
            serde_json::json!({"state": if busy {"thinking"} else {"idle"}, "busy": busy}),
        ));
    }

    let questions = questions(app);
    if !questions.iter().map(|q| &q.id).eq(&proj.questions) {
        proj.questions = questions.iter().map(|q| q.id.clone()).collect();
        out.push(questions_frame(&questions));
    }

    let (voice_label, level) = voice_label_level(app);
    let level_key = (level * 1000.0) as u32;
    if voice_label != proj.voice || level_key != proj.voice_level {
        proj.voice = voice_label.to_string();
        proj.voice_level = level_key;
        out.push(encode(
            "voice_state",
            "",
            serde_json::json!({"state": voice_label, "level": level}),
        ));
    }

    let current = last_assistant(app);
    if current != proj.turn {
        // Finish the previous turn first: a queued prompt can start the next
        // one in the same tick the last one ended.
        if let Some(prev) = proj.turn.and_then(|i| app.entries.get(i)) {
            project_turn(prev, proj, true, &mut out);
        }
        *proj = Projection {
            questions: std::mem::take(&mut proj.questions),
            busy: proj.busy,
            voice: std::mem::take(&mut proj.voice),
            voice_level: proj.voice_level,
            turn: current,
            ..Projection::default()
        };
        if let Some(i) = current {
            let user = i
                .checked_sub(1)
                .and_then(|u| app.entries.get(u))
                .filter(|e| matches!(e.role, crate::app::EntryRole::User))
                .map(|e| clamp_chars(&e.text, MAX_FRAME_CHARS).to_string())
                .unwrap_or_default();
            out.push(encode(
                "turn.started",
                "",
                serde_json::json!({"user": user}),
            ));
        }
    }
    if let Some(entry) = current.and_then(|i| app.entries.get(i)) {
        project_turn(entry, proj, false, &mut out);
    }
    out
}

fn questions(app: &App) -> Vec<crate::agent::approvals::Request> {
    app.approvals.as_ref().map_or_else(Vec::new, |a| a.list())
}

/// Every question still waiting for the owner; an empty list closes the prompt.
fn questions_frame(questions: &[crate::agent::approvals::Request]) -> String {
    encode(
        "permission.pending",
        "",
        serde_json::json!({"requests": questions}),
    )
}

/// Emits one turn's new text, tool rows, error and completion.
fn project_turn(
    entry: &crate::app::Entry,
    proj: &mut Projection,
    force_complete: bool,
    out: &mut Vec<String>,
) {
    // New text since the last frame, in bounded chunks.
    if let Some(rest) = entry.text.get(proj.sent..) {
        let mut rest = rest;
        while !rest.is_empty() {
            let chunk = clamp_chars(rest, MAX_FRAME_CHARS);
            out.push(encode(
                "assistant.delta",
                "",
                serde_json::json!({"text": chunk}),
            ));
            rest = &rest[chunk.len()..];
        }
    }
    proj.sent = entry.text.len();

    // Tool rows: a new row is a start; a row that stopped running is a finish.
    // Rows change in place, so counting them alone never saw a finish.
    proj.tools_done.resize(entry.tools.len(), false);
    proj.tools_output.resize(entry.tools.len(), 0);
    for (k, row) in entry.tools.iter().enumerate() {
        // What a running command prints, as it prints it (the bounded tail).
        let output_len = row.output.as_ref().map_or(0, String::len);
        if row.running && output_len != proj.tools_output[k] {
            proj.tools_output[k] = output_len;
            out.push(encode(
                "tool.output",
                "",
                serde_json::json!({
                    "index": k,
                    "name": row.name,
                    "output": safe_tool_block(row.output.as_deref().unwrap_or("")),
                }),
            ));
        }
        if k >= proj.tools_started {
            out.push(encode(
                "tool.started",
                "",
                serde_json::json!({
                    "name": row.name,
                    "detail": safe_tool_text(&row.detail),
                    "preview": row.preview.as_deref().map(safe_tool_block),
                }),
            ));
        }
        if !row.running && !proj.tools_done[k] {
            proj.tools_done[k] = true;
            out.push(encode(
                "tool.completed",
                "",
                serde_json::json!({
                    "index": k,
                    "name": row.name,
                    "ok": row.ok,
                    "detail": safe_tool_text(&row.detail),
                    "error": row.error.as_deref().map(safe_tool_text),
                    "preview": row.preview.as_deref().map(safe_tool_block),
                    "output": row.output.as_deref().map(safe_tool_block),
                    "elapsed_ms": row.elapsed.map(|d| d.as_millis() as u64),
                }),
            ));
        }
    }
    proj.tools_started = entry.tools.len();

    if let Some(err) = &entry.error {
        if !proj.error_sent {
            proj.error_sent = true;
            out.push(encode(
                "assistant.error",
                "",
                serde_json::json!({"message": safe_tool_text(err)}),
            ));
        }
    }

    let finished = !matches!(entry.phase, crate::app::Phase::Streaming);
    if (finished || force_complete) && !proj.completed {
        proj.completed = true;
        out.push(encode(
            "assistant.completed",
            "",
            serde_json::json!({
                "text": clamp_chars(&entry.text, MAX_FRAME_CHARS),
                "model": entry.model,
                "elapsed_ms": entry.elapsed.map(|d| d.as_millis()),
                "interrupted": matches!(entry.phase, crate::app::Phase::Interrupted),
                "usage": entry.usage.as_ref().map(|u| serde_json::json!({
                    "prompt_tokens": u.prompt_tokens,
                    "completion_tokens": u.completion_tokens,
                    "total_tokens": u.total_tokens,
                })),
            }),
        ));
    }
}

/// The recent conversation for a joining browser. The live entry is cut at
/// `proj.sent`, so the next delta continues it exactly.
fn snapshot(app: &App, proj: &Projection) -> serde_json::Value {
    let start = app.entries.len().saturating_sub(SNAPSHOT_ENTRIES);
    let entries: Vec<serde_json::Value> = app.entries[start..]
        .iter()
        .enumerate()
        .filter_map(|(k, e)| {
            let i = start + k;
            let role = match e.role {
                crate::app::EntryRole::User => "user",
                crate::app::EntryRole::Assistant => "assistant",
                crate::app::EntryRole::System => return None,
            };
            let live = proj.turn == Some(i);
            let text = if live {
                e.text.get(..proj.sent).unwrap_or(&e.text)
            } else {
                &e.text
            };
            let tools: Vec<serde_json::Value> = e
                .tools
                .iter()
                .map(|r| serde_json::json!({"name": r.name, "ok": r.ok, "running": r.running}))
                .collect();
            Some(serde_json::json!({
                "role": role,
                "text": clamp_chars(text, MAX_FRAME_CHARS),
                "streaming": live && !proj.completed,
                "tools": tools,
            }))
        })
        .collect();
    serde_json::json!({"entries": entries, "busy": app.is_busy()})
}

/// Drains voice events and returns the frames to broadcast.
///
/// Mirrors `app::voice::poll_voice`: silence ends the recording, a transcript
/// becomes a real turn through the same queue-aware path as typed text, and
/// failures surface as errors.
fn drain_voice(app: &mut App) -> Vec<String> {
    let mut frames = Vec::new();
    if let Some(notice) = app.startup_notice.take() {
        frames.push(encode(
            "toast",
            "",
            serde_json::json!({"message": notice, "kind": "info"}),
        ));
    }
    let events = app.voice_session_mut().poll();
    for event in events {
        match event {
            VoiceEvent::AutoStopped => app.voice_session_mut().stop_and_send(),
            VoiceEvent::BackupVoice(message) => frames.push(encode(
                "toast",
                "",
                serde_json::json!({"message": message, "kind": "info"}),
            )),
            VoiceEvent::Transcript(Ok(text)) if text.trim().is_empty() => frames.push(encode(
                "toast",
                "",
                serde_json::json!({"message": "I heard nothing. Check the microphone in System Settings > Sound > Input.", "kind": "info"}),
            )),
            VoiceEvent::Transcript(Ok(text)) => {
                frames.push(encode(
                    "voice.transcription.final",
                    "",
                    serde_json::json!({"text": clamp_chars(&text, MAX_FRAME_CHARS)}),
                ));
                app.submit_prompt(&text, true);
            }
            // A voice failure is not a failed turn: its own event, so the
            // dashboard reports it without putting the agent in an error state.
            VoiceEvent::Transcript(Err(e))
            | VoiceEvent::SpeechFailed(e)
            | VoiceEvent::MicFailed(e) => frames.push(encode(
                "voice.error",
                "",
                serde_json::json!({"message": safe_tool_text(&e)}),
            )),
        }
    }
    frames
}

#[cfg(test)]
mod tests {
    #[test]
    fn key_check_reasons_never_carry_provider_text() {
        let leaky = "HTTP 401: Incorrect API key provided: sk-abc123secret";
        let r = super::key_check_reason(leaky);
        assert_eq!(r, "the provider rejected this key");
        assert!(!r.contains("sk-abc"));
        assert_eq!(
            super::key_check_reason("operation timed out"),
            "the provider did not answer in time"
        );
        assert_eq!(
            super::key_check_reason("dns error"),
            "could not reach the provider to check the key"
        );
    }

    #[test]
    fn document_listing_finds_documents_and_stays_bounded() {
        let ws = tempfile::tempdir().unwrap();
        let p = ws.path();
        std::fs::create_dir_all(p.join("reports/2026")).unwrap();
        std::fs::create_dir_all(p.join(".hidden")).unwrap();
        std::fs::create_dir_all(p.join("node_modules/x")).unwrap();
        std::fs::create_dir_all(p.join("a/b/c/d")).unwrap();
        for f in [
            "memo.PDF",
            "reports/q3.docx",
            "reports/2026/scan.png",
            ".hidden/secret.pdf",
            "node_modules/x/readme.md",
            "tool.exe",
            "a/b/c/d/too-deep.pdf",
            "a/b/c/ok.txt",
        ] {
            std::fs::write(p.join(f), "x").unwrap();
        }
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("elsewhere.pdf"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), p.join("linked")).unwrap();

        let v = super::document_listing(p);
        let mut got: Vec<&str> = v["documents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["path"].as_str().unwrap())
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                "a/b/c/ok.txt",
                "memo.PDF",
                "reports/2026/scan.png",
                "reports/q3.docx"
            ]
        );
        assert_eq!(v["truncated"], false);
        let memo = v["documents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == "memo.PDF")
            .unwrap();
        assert_eq!(memo["ext"], "pdf");
    }

    use super::*;

    #[test]
    fn the_last_folder_is_found_again_and_a_missing_one_is_named() {
        let dir = std::env::temp_dir().join(format!("nova-last-ws-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("project")).unwrap();
        assert!(last_workspace_in(&dir).is_none());
        let project = dir.join("project").display().to_string();
        std::fs::write(dir.join("app-workspace"), &project).unwrap();
        assert_eq!(
            last_workspace_in(&dir),
            Some(Ok(PathBuf::from(project.clone())))
        );
        std::fs::remove_dir(dir.join("project")).unwrap();
        assert_eq!(last_workspace_in(&dir), Some(Err(project)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_ai_list_reads_a_to_z() {
        let mut list = vec![
            serde_json::json!({"label": "OpenCode", "models": ["b", "A"]}),
            serde_json::json!({"label": "xAI (Grok)"}),
            serde_json::json!({"label": "OpenAI"}),
            serde_json::json!({"label": "Anthropic"}),
        ];
        sort_by_label(&mut list);
        let labels: Vec<_> = list.iter().map(|v| v["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["Anthropic", "OpenAI", "OpenCode", "xAI (Grok)"]);
        assert_eq!(list[2]["models"], serde_json::json!(["A", "b"]));
    }

    #[test]
    fn a_backup_voice_keeps_the_chosen_gender() {
        let installed = ["en_GB-vctk-medium.onnx", "en_US-joe-medium.onnx"].map(PathBuf::from);
        let pick = |female, chosen| matching_backup(female, chosen, &installed);
        assert!(edge_is_female("en-US-JennyNeural") && !edge_is_female("en-US-EricNeural"));
        assert_eq!(
            pick(true, Some("en_US-joe-medium")).as_deref(),
            Some("en_GB-vctk-medium")
        );
        assert_eq!(
            pick(false, Some("en_GB-vctk-medium")).as_deref(),
            Some("en_US-joe-medium")
        );
        assert_eq!(
            pick(true, Some("my-own-voice")).as_deref(),
            Some("my-own-voice")
        );
    }

    #[test]
    fn users_validation_accepts_pictures_and_rejects_bad_input() {
        let mut u = Users::default_list();
        assert!(u.validate().is_ok());
        u.users.push(UserProfile {
            id: "ana".into(),
            name: "Ana".into(),
            avatar: Some("logo".into()),
        });
        u.users[0].avatar = Some("data:image/png;base64,iVBORw0KGgo=".into());
        assert!(u.validate().is_ok());
        let bad = |f: &dyn Fn(&mut Users)| {
            let mut x = u.clone();
            f(&mut x);
            x.validate().is_err()
        };
        assert!(bad(
            &|x| x.users[1].avatar = Some("javascript:alert(1)".into())
        ));
        assert!(bad(
            &|x| x.users[1].avatar = Some("data:image/svg+xml;base64,PHN2Zz4=".into())
        ));
        assert!(bad(&|x| x.users[1].avatar = Some(format!(
            "data:image/png;base64,{}",
            "A".repeat(AVATAR_MAX_BYTES)
        ))));
        assert!(bad(&|x| x.users[1].id = "master".into()), "duplicate id");
        assert!(bad(&|x| x.users[1].id = "../x".into()));
        assert!(bad(&|x| x.users[1].name = "  ".into()));
        assert!(bad(&|x| x.active = "nobody".into()));
        assert!(bad(&|x| x.users.clear()));
    }

    #[test]
    fn export_document_escapes_the_title_and_keeps_the_body() {
        let doc = export_document("<b>x</b> & \"y\"", "<h1>Body</h1>");
        assert!(doc.contains("<title>&lt;b&gt;x&lt;/b&gt; &amp; &quot;y&quot;</title>"));
        assert!(doc.contains("<body><h1>Body</h1></body>"));
        assert!(
            doc.contains("default-src 'none'"),
            "scripts and network are blocked"
        );
    }

    #[test]
    fn safe_tool_block_strips_ansi_keeps_lines_and_the_tail() {
        assert_eq!(
            safe_tool_block("\u{1b}[31mred\u{1b}[0m\r\nok\tdone\u{7}"),
            "red\nok\tdone "
        );
        let long = "x".repeat(MAX_FRAME_CHARS) + "END";
        let kept = safe_tool_block(&long);
        assert_eq!(kept.chars().count(), MAX_FRAME_CHARS);
        assert!(kept.ends_with("END"));
    }

    #[test]
    fn terminal_script_reports_status_and_folder() {
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(terminal_script("cd /; echo hi; echo oops >&2; false"))
            .output()
            .expect("sh");
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(text, "hi\noops\n\n\u{1e}1\u{1e}/\n");
    }

    #[test]
    fn signed_in_needs_a_live_session_cookie() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("p/Default")).unwrap();
        let db = rusqlite::Connection::open(dir.path().join("p/Default/Cookies")).unwrap();
        db.execute_batch(
            "CREATE TABLE cookies(host_key TEXT, name TEXT, expires_utc INTEGER);
             INSERT INTO cookies VALUES ('github.com','user_session',0),
               ('.google.com','SID',1), ('.facebook.com','other',0);",
        )
        .unwrap();
        drop(db);
        assert_eq!(
            signed_in(dir.path()).into_iter().collect::<Vec<_>>(),
            ["github.com"]
        );
    }

    #[test]
    fn attach_into_references_inside_and_copies_outside_without_overwriting() {
        let ws = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("notes.md"), "in").unwrap();
        let ext = outside.path().join("report.pdf");
        std::fs::write(&ext, "pdf").unwrap();
        let picked = vec![
            ws.path().join("notes.md"),
            ext.clone(),
            ext,
            outside.path().to_path_buf(),
        ];
        let (files, skipped) = attach_into(ws.path(), &picked);
        assert_eq!(
            files,
            vec![
                "notes.md",
                "attachments/report.pdf",
                "attachments/report-1.pdf"
            ]
        );
        assert_eq!(skipped.len(), 1, "a folder is skipped: {skipped:?}");
        assert_eq!(
            std::fs::read_to_string(ws.path().join("attachments/report-1.pdf")).unwrap(),
            "pdf"
        );
    }

    #[test]
    fn tool_text_is_bounded_and_stripped_of_controls() {
        let long = "x".repeat(TOOL_TEXT_MAX * 3);
        let safe = safe_tool_text(&long);
        assert!(safe.len() <= TOOL_TEXT_MAX);
        let dirty = "bad\u{7}\u{1b}[31mline";
        assert_eq!(safe_tool_text(dirty), "bad  [31mline");
    }

    #[test]
    fn loopback_origins_are_recognized() {
        assert!(origin_starts_with_loopback("http://localhost:8787"));
        assert!(origin_starts_with_loopback("http://127.0.0.1:8787"));
        assert!(origin_starts_with_loopback("http://127.0.0.1:8787/"));
        assert!(origin_starts_with_loopback("https://localhost"));
        assert!(!origin_starts_with_loopback("http://evil.example.com"));
        assert!(!origin_starts_with_loopback("http://127.0.0.1.evil.com"));
    }

    #[test]
    fn envelope_carries_version_and_sequence() {
        let frame = encode(
            "assistant.delta",
            "s_test",
            serde_json::json!({"text":"hi"}),
        );
        let v: serde_json::Value = serde_json::from_str(&frame).expect("valid json");
        assert_eq!(v["protocol_version"], PROTOCOL_VERSION);
        assert_eq!(v["type"], "assistant.delta");
        assert_eq!(v["session_id"], "s_test");
        assert!(v["seq"].is_u64());
        assert!(v["ts"].is_u64());
        assert_eq!(v["payload"]["text"], "hi");
    }

    #[test]
    fn legacy_and_envelope_messages_map_to_one_action() {
        let legacy: ClientMsg =
            serde_json::from_str(r#"{"type":"chat","text":"hello"}"#.to_string().as_str())
                .expect("legacy");
        assert!(matches!(legacy_action(legacy), Action::Chat(t) if t == "hello"));

        let env: ClientMsg = serde_json::from_str(
            r#"{"protocol_version":1,"type":"message.send","request_id":"r1","payload":{"text":"hi"}}"#,
        )
        .expect("envelope");
        assert!(matches!(legacy_action(env), Action::Chat(t) if t == "hi"));

        let interrupt: ClientMsg =
            serde_json::from_str(r#"{"protocol_version":1,"type":"response.interrupt"}"#)
                .expect("interrupt");
        assert!(matches!(legacy_action(interrupt), Action::Interrupt));

        let voice: ClientMsg =
            serde_json::from_str(r#"{"protocol_version":1,"type":"voice.start"}"#).expect("voice");
        assert!(matches!(legacy_action(voice), Action::VoiceToggle));
    }

    #[test]
    fn a_bad_frame_is_reported_not_fatal() {
        // The parser returns an error for unknown shapes; the caller answers
        // with an error frame and keeps the socket open.
        let bad: std::result::Result<ClientMsg, _> = serde_json::from_str("{not json");
        assert!(bad.is_err());
    }
}
