//! Action/Actor runtime for Tokio-based async ZLMediaKit applications.
//!
//! Architecture:
//! - Commands flow from [`ZlmHandle`] (or [`ZlmHandle::dispatch`] with [`ZlmAction`]) into a
//!   single [`ZlmRuntime`] actor task that owns managed `ProxyPlayer`, `Pusher`, and `RtpServer`
//!   instances.
//! - Events flow out from ZLMediaKit C callbacks via non-blocking `try_send` into a control/event
//!   channel ([`ZlmEvent`]) and an isolated high-volume log channel ([`LogMessage`]).
//! - Auth and HTTP hooks carry `Owned*Invoker` responders (`Send`) that can be moved into
//!   `tokio::spawn` tasks and automatically send a safe fallback response if dropped.

use std::{
    collections::HashMap,
    fmt,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use tokio::{
    sync::{mpsc, oneshot, watch, OwnedSemaphorePermit, Semaphore},
    task::{JoinHandle, JoinSet},
};

use rszlm::{
    event::{
        Event, LogMessage, MediaSendRtpStopMessage, OwnedHttpResponseInvoker,
        OwnedPublishAuthInvoker, OwnedRtspAuthInvoker, OwnedRtspGetRealmInvoker, EVENTS,
    },
    init::{set_global_option, EnvIni, EnvInitBuilder},
    obj::{
        HttpRequestSnapshot, MediaInfoSnapshot, MediaSource, MediaSourceSnapshot, OwnedAuthInvoker,
        OwnedHttpAccessPathInvoker, Parser, RecordInfoSnapshot, SockInfoSnapshot,
    },
    player::{ProxyPlayer, ProxyPlayerBuilder},
    pusher::{Pusher, PusherBuilder},
    recorder::Recorder,
    server::{
        http_server_start, rtmp_server_start, rtp_server_start, rtsp_server_start,
        shell_server_start, srt_server_start, stop_all_server, RtpServer, RtpServerBuilder,
        RtpServerTcpMode,
    },
    DEFAULT_VHOST,
};

use crate::{
    async_api::{self, AsyncError},
    event::EVENT_OWNERS,
};

struct ActiveRuntimeGuard {
    _owner: tokio::sync::OwnedRwLockWriteGuard<()>,
    stop_servers: bool,
    owns_hooks: bool,
}

impl Drop for ActiveRuntimeGuard {
    fn drop(&mut self) {
        if self.stop_servers {
            stop_all_server();
        }
        if self.owns_hooks {
            EVENTS
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .clear_all();
        }
    }
}

/// Canonical `(vhost, app, stream)` identifier for ZLMediaKit streams and proxies.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StreamKey {
    pub vhost: String,
    pub app: String,
    pub stream: String,
}

impl StreamKey {
    pub fn new(
        vhost: impl Into<String>,
        app: impl Into<String>,
        stream: impl Into<String>,
    ) -> Self {
        Self {
            vhost: vhost.into(),
            app: app.into(),
            stream: stream.into(),
        }
    }

    pub fn with_default_vhost(app: impl Into<String>, stream: impl Into<String>) -> Self {
        Self::new(DEFAULT_VHOST, app, stream)
    }
}

impl fmt::Display for StreamKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.vhost, self.app, self.stream)
    }
}

/// Canonical `(schema, vhost, app, stream)` identifier for managed [`Pusher`] instances.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PusherKey {
    pub schema: String,
    pub vhost: String,
    pub app: String,
    pub stream: String,
}

impl PusherKey {
    pub fn new(
        schema: impl Into<String>,
        vhost: impl Into<String>,
        app: impl Into<String>,
        stream: impl Into<String>,
    ) -> Self {
        Self {
            schema: schema.into(),
            vhost: vhost.into(),
            app: app.into(),
            stream: stream.into(),
        }
    }

    pub fn with_default_vhost(
        schema: impl Into<String>,
        app: impl Into<String>,
        stream: impl Into<String>,
    ) -> Self {
        Self::new(schema, DEFAULT_VHOST, app, stream)
    }
}

impl fmt::Display for PusherKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}://{}/{}/{}",
            self.schema, self.vhost, self.app, self.stream
        )
    }
}

/// Error returned by [`ZlmRuntime`] and [`ZlmHandle`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    /// Another [`ZlmRuntime`] or direct async event subscription is active.
    AlreadyRunning,
    /// The actor task has stopped or its channel closed.
    RuntimeClosed,
    /// The actor is running but its command queue has no free capacity.
    QueueFull,
    /// The actor panicked or its Tokio runtime canceled the task.
    ActorFailed(String),
    /// All asynchronous operation slots are occupied.
    TooManyOperations,
    /// A managed resource with the same key already exists.
    AlreadyExists(String),
    /// A configured ZLMediaKit listener failed to bind (`start` returned `0`).
    ServerBindFailed { name: &'static str, port: u16 },
    /// Underlying async ZLMediaKit call failed.
    Async(AsyncError),
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ActionError::AlreadyRunning => {
                write!(
                    f,
                    "global events are already in use by ZlmRuntime or async subscriptions"
                )
            }
            ActionError::RuntimeClosed => write!(f, "ZlmRuntime actor is closed"),
            ActionError::QueueFull => write!(f, "ZlmRuntime action queue is full"),
            ActionError::ActorFailed(reason) => write!(f, "ZlmRuntime actor failed: {reason}"),
            ActionError::TooManyOperations => write!(f, "too many pending ZLMediaKit operations"),
            ActionError::AlreadyExists(key) => write!(f, "managed resource already exists: {key}"),
            ActionError::ServerBindFailed { name, port } => {
                write!(f, "failed to start ZLMediaKit {name} server on port {port}")
            }
            ActionError::Async(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ActionError {}

impl From<AsyncError> for ActionError {
    fn from(err: AsyncError) -> Self {
        Self::Async(err)
    }
}

/// Optional environment initialization parameters applied once on [`ZlmRuntime::start`].
#[derive(Debug, Clone, Default)]
pub struct EnvInitConfig {
    pub thread_num: Option<i32>,
    pub log_level: Option<i32>,
    pub log_mask: Option<i32>,
    pub log_file_path: Option<String>,
    pub log_file_days: Option<i32>,
    pub ini: Option<String>,
    pub ini_is_path: bool,
    pub ssl: Option<String>,
    pub ssl_is_path: Option<i32>,
    pub ssl_pwd: Option<String>,
}

/// Network listeners to start when [`ZlmRuntime::start`] runs (`port = 0` picks an ephemeral port).
#[derive(Debug, Clone, Default)]
pub struct ServerConfig {
    pub http: Option<(u16, bool)>,
    pub rtsp: Option<(u16, bool)>,
    pub rtmp: Option<(u16, bool)>,
    pub rtp: Option<u16>,
    pub srt: Option<u16>,
    pub shell: Option<u16>,
    #[cfg(feature = "webrtc")]
    pub rtc: Option<u16>,
    #[cfg(feature = "webrtc")]
    pub signaling: Option<(u16, bool)>,
    #[cfg(feature = "webrtc")]
    pub ice: Option<u16>,
}

/// Actual ports bound by [`ZlmRuntime::start`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoundPorts {
    pub http: Option<u16>,
    pub rtsp: Option<u16>,
    pub rtmp: Option<u16>,
    pub rtp: Option<u16>,
    pub srt: Option<u16>,
    pub shell: Option<u16>,
    #[cfg(feature = "webrtc")]
    pub rtc: Option<u16>,
    #[cfg(feature = "webrtc")]
    pub signaling: Option<u16>,
    #[cfg(feature = "webrtc")]
    pub ice: Option<u16>,
}

/// Controls which global ZLMediaKit event callbacks [`ZlmRuntime`] subscribes to.
///
/// Responder hooks (`media_play`, `media_publish`, `http_request`, `http_access`,
/// `rtsp_get_realm`, `rtsp_auth`, `shell_login`) default to `false` so unsubscribed
/// hooks retain ZLMediaKit's default behavior without blocking or requiring a responder.
#[derive(Debug, Clone)]
pub struct HookSubscriptions {
    pub media_changed: bool,
    pub media_no_reader: bool,
    pub media_not_found: bool,
    pub record_mp4: bool,
    pub record_ts: bool,
    pub flow_report: bool,
    pub media_send_rtp_stop: bool,
    pub media_play: bool,
    pub media_publish: bool,
    pub http_request: bool,
    pub http_access: bool,
    pub rtsp_get_realm: bool,
    pub rtsp_auth: bool,
    pub shell_login: bool,
    pub log: bool,
}

impl Default for HookSubscriptions {
    fn default() -> Self {
        Self {
            media_changed: true,
            media_no_reader: true,
            media_not_found: true,
            record_mp4: true,
            record_ts: true,
            flow_report: true,
            media_send_rtp_stop: true,
            media_play: false,
            media_publish: false,
            http_request: false,
            http_access: false,
            rtsp_get_realm: false,
            rtsp_auth: false,
            shell_login: false,
            log: false,
        }
    }
}

/// Synchronous predicate deciding whether `on_http_request` claims `consumed = true`
/// and forwards the request to [`ZlmEvent::HttpRequest`].
pub type HttpMatcher = Arc<dyn Fn(&Parser<'_>) -> bool + Send + Sync>;

/// Configuration for [`ZlmRuntime::start`].
#[derive(Clone)]
pub struct RuntimeConfig {
    /// If `Some`, invokes `EnvInitBuilder` before applying `ini_options` and starting servers.
    /// Leave `None` if the process already initialized ZLMediaKit.
    pub env_init: Option<EnvInitConfig>,
    /// Global ini key/value pairs applied via `set_global_option` at startup.
    pub ini_options: Vec<(String, String)>,
    pub servers: ServerConfig,
    pub hooks: HookSubscriptions,
    /// When `hooks.http_request` is `true`, requests matching `http_matcher` (or all requests
    /// when `None`) set `consumed = true` and emit [`ZlmEvent::HttpRequest`].
    pub http_matcher: Option<HttpMatcher>,
    /// Return value for `on_media_not_found`: `false` waits for async stream registration,
    /// `true` closes the player immediately.
    pub media_not_found_close: bool,
    /// Whether shutdown stops global listeners. Partial startup failures always
    /// call `stop_all_server()` because ZLM cannot stop individual listeners.
    pub stop_servers_on_shutdown: bool,
    /// Queue capacity and maximum simultaneous statistic/SDP tasks (minimum one).
    pub action_buffer: usize,
    pub event_buffer: usize,
    pub log_buffer: usize,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            env_init: None,
            ini_options: Vec::new(),
            servers: ServerConfig::default(),
            hooks: HookSubscriptions::default(),
            http_matcher: None,
            media_not_found_close: false,
            stop_servers_on_shutdown: true,
            action_buffer: 256,
            event_buffer: 256,
            log_buffer: 512,
        }
    }
}

/// Configuration for [`ZlmAction::StartProxy`].
#[derive(Debug, Clone, Default)]
pub struct ProxyConfig {
    pub hls_enabled: bool,
    pub mp4_enabled: bool,
    pub retry_count: Option<i32>,
    pub options: Vec<(String, String)>,
    pub ini_options: Vec<(String, String)>,
}

/// Configuration for [`ZlmAction::StartPusher`].
#[derive(Debug, Clone, Default)]
pub struct PusherConfig {
    pub options: Vec<(String, String)>,
}

/// Configuration for [`ZlmAction::OpenRtpServer`].
#[derive(Debug, Clone)]
pub struct RtpServerConfig {
    pub port: u16,
    pub tcp_mode: RtpServerTcpMode,
    pub vhost: String,
    pub app: String,
    pub multiplex: bool,
}

impl Default for RtpServerConfig {
    fn default() -> Self {
        Self {
            port: 0,
            tcp_mode: RtpServerTcpMode::Disabled,
            vhost: DEFAULT_VHOST.to_string(),
            app: "rtp".to_string(),
            multiplex: false,
        }
    }
}

/// Filter passed to [`ZlmAction::ListSources`].
#[derive(Debug, Clone, Default)]
pub struct SourceFilter {
    pub schema: Option<String>,
    pub vhost: Option<String>,
    pub app: Option<String>,
    pub stream: Option<String>,
}

/// Commands processed by the [`ZlmRuntime`] actor.
pub enum ZlmAction {
    StartProxy {
        key: StreamKey,
        url: String,
        config: ProxyConfig,
        reply: oneshot::Sender<Result<(), ActionError>>,
    },
    StopProxy {
        key: StreamKey,
        reply: oneshot::Sender<bool>,
    },
    ListProxies {
        reply: oneshot::Sender<Vec<StreamKey>>,
    },
    StartPusher {
        key: PusherKey,
        url: String,
        config: PusherConfig,
        reply: oneshot::Sender<Result<(), ActionError>>,
    },
    StopPusher {
        key: PusherKey,
        reply: oneshot::Sender<bool>,
    },
    ListPushers {
        reply: oneshot::Sender<Vec<PusherKey>>,
    },
    OpenRtpServer {
        stream_id: String,
        config: RtpServerConfig,
        reply: oneshot::Sender<Result<u16, ActionError>>,
    },
    CloseRtpServer {
        stream_id: String,
        reply: oneshot::Sender<bool>,
    },
    ListRtpServers {
        reply: oneshot::Sender<Vec<(String, u16)>>,
    },
    CloseSource {
        key: StreamKey,
        schema: Option<String>,
        force: bool,
        reply: oneshot::Sender<bool>,
    },
    ListSources {
        filter: SourceFilter,
        reply: oneshot::Sender<Vec<MediaSourceSnapshot>>,
    },
    StartRecord {
        record_type: u32,
        key: StreamKey,
        file_path: String,
        max_seconds: usize,
        reply: oneshot::Sender<i32>,
    },
    StopRecord {
        record_type: u32,
        key: StreamKey,
        reply: oneshot::Sender<i32>,
    },
    IsRecording {
        record_type: u32,
        key: StreamKey,
        reply: oneshot::Sender<bool>,
    },
    GetStatistic {
        reply: oneshot::Sender<Result<String, ActionError>>,
    },
    #[cfg(feature = "webrtc")]
    GetAnswerSdp {
        typ: String,
        offer: String,
        url: String,
        reply: oneshot::Sender<Result<String, ActionError>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

/// Events emitted by ZLMediaKit callbacks and managed resources.
pub enum ZlmEvent {
    MediaRegist(MediaSourceSnapshot),
    MediaUnregist(MediaSourceSnapshot),
    MediaNoReader(MediaSourceSnapshot),
    MediaNotFound {
        info: MediaInfoSnapshot,
        sender: SockInfoSnapshot,
    },
    RecordMp4(RecordInfoSnapshot),
    RecordTs(RecordInfoSnapshot),
    FlowReport {
        info: MediaInfoSnapshot,
        total_bytes: usize,
        total_seconds: usize,
        is_player: bool,
        sender: SockInfoSnapshot,
    },
    MediaSendRtpStop(MediaSendRtpStopMessage),
    ProxyPlayResult {
        key: StreamKey,
        err: i32,
        what: String,
        sys_err: i32,
    },
    ProxyClosed {
        key: StreamKey,
        err: i32,
        what: String,
        sys_err: i32,
    },
    RtpServerDetached {
        stream_id: String,
    },
    PusherResult {
        key: PusherKey,
        err_code: i32,
        err_msg: String,
    },
    PusherShutdown {
        key: PusherKey,
        err_code: i32,
        err_msg: String,
    },
    MediaPlay {
        info: MediaInfoSnapshot,
        sender: SockInfoSnapshot,
        responder: OwnedAuthInvoker,
    },
    MediaPublish {
        info: MediaInfoSnapshot,
        sender: SockInfoSnapshot,
        responder: OwnedPublishAuthInvoker,
    },
    HttpRequest {
        request: HttpRequestSnapshot,
        sender: SockInfoSnapshot,
        responder: OwnedHttpResponseInvoker,
    },
    HttpAccess {
        request: HttpRequestSnapshot,
        path: String,
        is_dir: bool,
        sender: SockInfoSnapshot,
        responder: OwnedHttpAccessPathInvoker,
    },
    RtspGetRealm {
        info: MediaInfoSnapshot,
        sender: SockInfoSnapshot,
        responder: OwnedRtspGetRealmInvoker,
    },
    RtspAuth {
        info: MediaInfoSnapshot,
        realm: String,
        user_name: String,
        must_no_encrypt: bool,
        sender: SockInfoSnapshot,
        responder: OwnedRtspAuthInvoker,
    },
    ShellLogin {
        user_name: String,
        passwd: String,
        sender: SockInfoSnapshot,
        responder: OwnedAuthInvoker,
    },
}

enum InstanceResult {
    Proxy {
        key: StreamKey,
        err: i32,
        what: String,
        sys_err: i32,
    },
    Pusher {
        key: PusherKey,
        err_code: i32,
        err_msg: String,
    },
}

impl InstanceResult {
    fn current_event<P, U>(
        self,
        instance_id: u64,
        proxies: &HashMap<StreamKey, (u64, P)>,
        pushers: &HashMap<PusherKey, (u64, U)>,
    ) -> Option<ZlmEvent> {
        match self {
            Self::Proxy {
                key,
                err,
                what,
                sys_err,
            } if proxies.get(&key)?.0 == instance_id => Some(ZlmEvent::ProxyPlayResult {
                key,
                err,
                what,
                sys_err,
            }),
            Self::Pusher {
                key,
                err_code,
                err_msg,
            } if pushers.get(&key)?.0 == instance_id => Some(ZlmEvent::PusherResult {
                key,
                err_code,
                err_msg,
            }),
            _ => None,
        }
    }
}

enum InternalMsg {
    Result {
        instance_id: u64,
        result: InstanceResult,
        _slot: OwnedSemaphorePermit,
    },
    ProxyClosed {
        key: StreamKey,
        instance_id: u64,
        err: i32,
        what: String,
        sys_err: i32,
    },
    RtpServerDetached {
        stream_id: String,
        instance_id: u64,
    },
    PusherShutdown {
        key: PusherKey,
        instance_id: u64,
        err_code: i32,
        err_msg: String,
    },
}

/// Cloneable async handle to dispatch [`ZlmAction`]s to the running [`ZlmRuntime`].
#[derive(Clone)]
pub struct ZlmHandle {
    action_tx: mpsc::Sender<ZlmAction>,
    shutdown_tx: watch::Sender<()>,
    bound_ports: BoundPorts,
    dropped_events: Arc<AtomicU64>,
    dropped_logs: Arc<AtomicU64>,
}

impl ZlmHandle {
    /// Sends a raw [`ZlmAction`] into the actor queue.
    pub async fn dispatch(&self, action: ZlmAction) -> Result<(), ActionError> {
        self.action_tx
            .send(action)
            .await
            .map_err(|_| ActionError::RuntimeClosed)
    }

    /// Attempts to send a [`ZlmAction`] without awaiting (useful inside sync contexts).
    /// Returns [`ActionError::QueueFull`] on backpressure and
    /// [`ActionError::RuntimeClosed`] when the actor has stopped accepting actions.
    pub fn try_dispatch(&self, action: ZlmAction) -> Result<(), ActionError> {
        self.action_tx.try_send(action).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => ActionError::QueueFull,
            mpsc::error::TrySendError::Closed(_) => ActionError::RuntimeClosed,
        })
    }

    pub fn bound_ports(&self) -> &BoundPorts {
        &self.bound_ports
    }

    pub fn dropped_events(&self) -> u64 {
        self.dropped_events.load(Ordering::Relaxed)
    }

    pub fn dropped_logs(&self) -> u64 {
        self.dropped_logs.load(Ordering::Relaxed)
    }

    pub async fn start_proxy(
        &self,
        key: StreamKey,
        url: impl Into<String>,
        config: ProxyConfig,
    ) -> Result<(), ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::StartProxy {
            key,
            url: url.into(),
            config,
            reply,
        })
        .await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)?
    }

    pub async fn stop_proxy(&self, key: StreamKey) -> Result<bool, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::StopProxy { key, reply }).await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn list_proxies(&self) -> Result<Vec<StreamKey>, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::ListProxies { reply }).await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn start_pusher(
        &self,
        key: PusherKey,
        url: impl Into<String>,
        config: PusherConfig,
    ) -> Result<(), ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::StartPusher {
            key,
            url: url.into(),
            config,
            reply,
        })
        .await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)?
    }

    pub async fn stop_pusher(&self, key: PusherKey) -> Result<bool, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::StopPusher { key, reply }).await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn list_pushers(&self) -> Result<Vec<PusherKey>, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::ListPushers { reply }).await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn open_rtp_server(
        &self,
        stream_id: impl Into<String>,
        config: RtpServerConfig,
    ) -> Result<u16, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::OpenRtpServer {
            stream_id: stream_id.into(),
            config,
            reply,
        })
        .await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)?
    }

    pub async fn close_rtp_server(
        &self,
        stream_id: impl Into<String>,
    ) -> Result<bool, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::CloseRtpServer {
            stream_id: stream_id.into(),
            reply,
        })
        .await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn list_rtp_servers(&self) -> Result<Vec<(String, u16)>, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::ListRtpServers { reply }).await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn close_source(
        &self,
        key: StreamKey,
        schema: Option<String>,
        force: bool,
    ) -> Result<bool, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::CloseSource {
            key,
            schema,
            force,
            reply,
        })
        .await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn list_sources(
        &self,
        filter: SourceFilter,
    ) -> Result<Vec<MediaSourceSnapshot>, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::ListSources { filter, reply })
            .await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn start_record(
        &self,
        record_type: u32,
        key: StreamKey,
        file_path: impl Into<String>,
        max_seconds: usize,
    ) -> Result<i32, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::StartRecord {
            record_type,
            key,
            file_path: file_path.into(),
            max_seconds,
            reply,
        })
        .await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn stop_record(&self, record_type: u32, key: StreamKey) -> Result<i32, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::StopRecord {
            record_type,
            key,
            reply,
        })
        .await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn is_recording(
        &self,
        record_type: u32,
        key: StreamKey,
    ) -> Result<bool, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::IsRecording {
            record_type,
            key,
            reply,
        })
        .await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)
    }

    pub async fn get_statistic(&self) -> Result<String, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::GetStatistic { reply }).await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)?
    }

    #[cfg(feature = "webrtc")]
    pub async fn get_answer_sdp(
        &self,
        typ: impl Into<String>,
        offer: impl Into<String>,
        url: impl Into<String>,
    ) -> Result<String, ActionError> {
        let (reply, rx) = oneshot::channel();
        self.dispatch(ZlmAction::GetAnswerSdp {
            typ: typ.into(),
            offer: offer.into(),
            url: url.into(),
            reply,
        })
        .await?;
        rx.await.map_err(|_| ActionError::RuntimeClosed)?
    }

    /// Signals shutdown independently of the action queue, then waits for cleanup.
    pub async fn shutdown(&self) -> Result<(), ActionError> {
        self.shutdown_tx
            .send(())
            .map_err(|_| ActionError::RuntimeClosed)?;
        self.shutdown_tx.closed().await;
        Ok(())
    }
}

/// Owns the running Tokio actor task and event/log receivers for ZLMediaKit.
pub struct ZlmRuntime {
    handle: ZlmHandle,
    event_rx: Option<mpsc::Receiver<ZlmEvent>>,
    log_rx: Option<mpsc::Receiver<LogMessage>>,
    actor_task: JoinHandle<()>,
}

impl ZlmRuntime {
    /// Initializes ZLMediaKit, installs hooks before binding listeners, then
    /// spawns the actor task on the current Tokio runtime.
    pub fn start(config: RuntimeConfig) -> Result<Self, ActionError> {
        let mut guard = ActiveRuntimeGuard {
            _owner: Arc::clone(&EVENT_OWNERS)
                .try_write_owned()
                .map_err(|_| ActionError::AlreadyRunning)?,
            stop_servers: false,
            owns_hooks: false,
        };

        // Check the executor before changing global state or opening listeners.
        let executor = tokio::runtime::Handle::current();
        if let Some(env_cfg) = &config.env_init {
            apply_env_init(env_cfg);
        }
        for (k, v) in &config.ini_options {
            set_global_option(k, v);
        }

        let (action_tx, action_rx) = mpsc::channel(config.action_buffer.max(1));
        let (event_tx, event_rx) = mpsc::channel(config.event_buffer.max(1));
        let (log_tx, log_rx) = mpsc::channel(config.log_buffer.max(1));
        let (internal_tx, internal_rx) = mpsc::unbounded_channel();
        let (shutdown_tx, shutdown_rx) = watch::channel(());
        let dropped_events = Arc::new(AtomicU64::new(0));
        let dropped_logs = Arc::new(AtomicU64::new(0));

        guard.owns_hooks = true;
        let previous =
            install_event_hooks(&config, &event_tx, &log_tx, &dropped_events, &dropped_logs);

        let mut bound_ports = BoundPorts::default();
        if let Err(err) = start_configured_servers(&config.servers, &mut bound_ports) {
            // Only roll back if this attempt actually started a listener.
            if bound_ports != BoundPorts::default() {
                stop_all_server();
            }
            EVENTS
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .restore(previous);
            guard.owns_hooks = false;
            return Err(err);
        }
        drop(previous);
        guard.stop_servers = config.stop_servers_on_shutdown;

        // Construct the owner before spawning so even an unpolled task cleans up.
        let state = ActorState {
            next_id: 0,
            proxies: HashMap::new(),
            pushers: HashMap::new(),
            rtp_servers: HashMap::new(),
            internal_tx,
            event_tx,
            dropped_events: Arc::clone(&dropped_events),
            operations: Operations::new(config.action_buffer.max(1)),
            _guard: guard,
        };
        let actor_task = executor.spawn(run_actor(action_rx, internal_rx, shutdown_rx, state));

        let handle = ZlmHandle {
            action_tx,
            shutdown_tx,
            bound_ports,
            dropped_events,
            dropped_logs,
        };

        Ok(Self {
            handle,
            event_rx: Some(event_rx),
            log_rx: if config.hooks.log { Some(log_rx) } else { None },
            actor_task,
        })
    }

    pub fn handle(&self) -> ZlmHandle {
        self.handle.clone()
    }

    pub fn bound_ports(&self) -> &BoundPorts {
        self.handle.bound_ports()
    }

    /// Takes ownership of the [`ZlmEvent`] receiver (may only be called once).
    pub fn take_events(&mut self) -> Option<mpsc::Receiver<ZlmEvent>> {
        self.event_rx.take()
    }

    /// Takes ownership of the isolated [`LogMessage`] receiver when `hooks.log` is enabled.
    pub fn take_logs(&mut self) -> Option<mpsc::Receiver<LogMessage>> {
        self.log_rx.take()
    }

    /// Gracefully stops the actor, drops all managed handles, clears `EVENTS`, and
    /// optionally calls `stop_all_server()`.
    /// Returns [`ActionError::ActorFailed`] on cancellation or panic.
    /// The signal is sent immediately, even if the returned future is dropped.
    pub fn shutdown(self) -> impl std::future::Future<Output = Result<(), ActionError>> {
        // A handle may have already requested shutdown. The join determines
        // whether the actor actually terminated successfully.
        let _ = self.handle.shutdown_tx.send(());
        async move {
            self.actor_task
                .await
                .map_err(|err| ActionError::ActorFailed(err.to_string()))
        }
    }
}

fn apply_env_init(cfg: &EnvInitConfig) {
    let mut builder = EnvInitBuilder::new();
    if let Some(n) = cfg.thread_num {
        builder = builder.thread_num(n);
    }
    if let Some(lvl) = cfg.log_level {
        builder = builder.log_level(lvl);
    }
    if let Some(mask) = cfg.log_mask {
        builder = builder.log_mask(mask);
    }
    if let Some(path) = &cfg.log_file_path {
        builder = builder.log_file_path(path);
    }
    if let Some(days) = cfg.log_file_days {
        builder = builder.log_file_days(days);
    }
    if let Some(ini) = &cfg.ini {
        if cfg.ini_is_path {
            builder = builder.ini_by_file(ini);
        } else {
            builder = builder.ini(ini);
        }
    }
    if let Some(ssl) = &cfg.ssl {
        builder = builder.ssl(ssl);
    }
    if let Some(is_path) = cfg.ssl_is_path {
        builder = builder.ssl_is_path(is_path);
    }
    if let Some(pwd) = &cfg.ssl_pwd {
        builder = builder.ssl_pwd(pwd);
    }
    builder.build();
}

fn start_configured_servers(cfg: &ServerConfig, ports: &mut BoundPorts) -> Result<(), ActionError> {
    if let Some((port, ssl)) = cfg.http {
        let bound = http_server_start(port, ssl);
        if bound == 0 {
            return Err(ActionError::ServerBindFailed { name: "http", port });
        }
        ports.http = Some(bound);
    }
    if let Some((port, ssl)) = cfg.rtsp {
        let bound = rtsp_server_start(port, ssl);
        if bound == 0 {
            return Err(ActionError::ServerBindFailed { name: "rtsp", port });
        }
        ports.rtsp = Some(bound);
    }
    if let Some((port, ssl)) = cfg.rtmp {
        let bound = rtmp_server_start(port, ssl);
        if bound == 0 {
            return Err(ActionError::ServerBindFailed { name: "rtmp", port });
        }
        ports.rtmp = Some(bound);
    }
    if let Some(port) = cfg.rtp {
        let bound = rtp_server_start(port);
        if bound == 0 {
            return Err(ActionError::ServerBindFailed { name: "rtp", port });
        }
        ports.rtp = Some(bound);
    }
    if let Some(port) = cfg.srt {
        let bound = srt_server_start(port);
        if bound == 0 {
            return Err(ActionError::ServerBindFailed { name: "srt", port });
        }
        ports.srt = Some(bound);
    }
    if let Some(port) = cfg.shell {
        let bound = shell_server_start(port);
        if bound == 0 {
            return Err(ActionError::ServerBindFailed {
                name: "shell",
                port,
            });
        }
        ports.shell = Some(bound);
    }
    #[cfg(feature = "webrtc")]
    {
        if let Some(port) = cfg.rtc {
            let bound = rszlm::webrtc::rtc_server_start(port);
            if bound == 0 {
                return Err(ActionError::ServerBindFailed { name: "rtc", port });
            }
            ports.rtc = Some(bound);
        }
        if let Some((port, ssl)) = cfg.signaling {
            let bound = rszlm::webrtc::signaling_server_start(port, ssl);
            if bound == 0 {
                return Err(ActionError::ServerBindFailed {
                    name: "signaling",
                    port,
                });
            }
            ports.signaling = Some(bound);
        }
        if let Some(port) = cfg.ice {
            // Note: upstream `mk_ice_server_start` returns 0 even on success.
            let bound = rszlm::webrtc::ice_server_start(port);
            ports.ice = Some(bound);
        }
    }
    Ok(())
}

fn emit_event(tx: &mpsc::Sender<ZlmEvent>, dropped: &AtomicU64, event: ZlmEvent) {
    if tx.try_send(event).is_err() {
        dropped.fetch_add(1, Ordering::Relaxed);
    }
}

fn install_event_hooks(
    config: &RuntimeConfig,
    event_tx: &mpsc::Sender<ZlmEvent>,
    log_tx: &mpsc::Sender<LogMessage>,
    dropped_events: &Arc<AtomicU64>,
    dropped_logs: &Arc<AtomicU64>,
) -> Event {
    let mut events = EVENTS.write().unwrap_or_else(|e| e.into_inner());
    let previous = std::mem::take(&mut *events);
    events.clear_all();

    let hooks = &config.hooks;

    if hooks.media_changed {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_media_changed(move |msg| {
            let ev = match msg {
                rszlm::event::MediaChangedMessage::Regist(src) => {
                    ZlmEvent::MediaRegist(src.to_snapshot())
                }
                rszlm::event::MediaChangedMessage::UnRegist(src) => {
                    ZlmEvent::MediaUnregist(src.to_unregist_snapshot())
                }
            };
            emit_event(&tx, &dropped, ev);
        });
    }

    if hooks.media_no_reader {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_media_no_reader(move |msg| {
            emit_event(
                &tx,
                &dropped,
                ZlmEvent::MediaNoReader(msg.sender.to_snapshot()),
            );
        });
    }

    if hooks.media_not_found {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        let close = config.media_not_found_close;
        events.on_media_not_found(move |msg| {
            emit_event(
                &tx,
                &dropped,
                ZlmEvent::MediaNotFound {
                    info: msg.url_info.to_snapshot(),
                    sender: msg.sock_info.to_snapshot(),
                },
            );
            close
        });
    }

    if hooks.record_mp4 {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_record_mp4(move |msg| {
            emit_event(&tx, &dropped, ZlmEvent::RecordMp4(msg.mp4.to_snapshot()));
        });
    }

    if hooks.record_ts {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_record_ts(move |msg| {
            emit_event(&tx, &dropped, ZlmEvent::RecordTs(msg.ts.to_snapshot()));
        });
    }

    if hooks.flow_report {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_flow_report(move |msg| {
            emit_event(
                &tx,
                &dropped,
                ZlmEvent::FlowReport {
                    info: msg.url_info.to_snapshot(),
                    total_bytes: msg.total_bytes,
                    total_seconds: msg.total_seconds,
                    is_player: msg.is_player,
                    sender: msg.sender.to_snapshot(),
                },
            );
        });
    }

    if hooks.media_send_rtp_stop {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_media_send_rtp_stop(move |msg| {
            emit_event(&tx, &dropped, ZlmEvent::MediaSendRtpStop(msg));
        });
    }

    if hooks.media_play {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_media_play_with_invoker(move |msg| {
            emit_event(
                &tx,
                &dropped,
                ZlmEvent::MediaPlay {
                    info: msg.url_info.to_snapshot(),
                    sender: msg.sender.to_snapshot(),
                    responder: msg.invoker.to_owned(),
                },
            );
        });
    }

    if hooks.media_publish {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_media_publish(move |msg| {
            emit_event(
                &tx,
                &dropped,
                ZlmEvent::MediaPublish {
                    info: msg.url_info.to_snapshot(),
                    sender: msg.sender_inner.to_snapshot(),
                    responder: msg.auth_invoker.to_owned(),
                },
            );
        });
    }

    if hooks.http_request {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        let matcher = config.http_matcher.clone();
        events.on_http_request(move |msg| {
            let matched = matcher.as_ref().is_none_or(|m| m(&msg.parser));
            if !matched {
                return false;
            }
            emit_event(
                &tx,
                &dropped,
                ZlmEvent::HttpRequest {
                    request: msg.parser.to_snapshot(),
                    sender: msg.sender.to_snapshot(),
                    responder: msg.invoker.to_owned(),
                },
            );
            true
        });
    }

    if hooks.http_access {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_http_access(move |msg| {
            emit_event(
                &tx,
                &dropped,
                ZlmEvent::HttpAccess {
                    request: msg.parser.to_snapshot(),
                    path: msg.path,
                    is_dir: msg.is_dir,
                    sender: msg.sender.to_snapshot(),
                    responder: msg.invoker.to_owned(),
                },
            );
        });
    }

    if hooks.rtsp_get_realm {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_rtsp_get_realm(move |msg| {
            emit_event(
                &tx,
                &dropped,
                ZlmEvent::RtspGetRealm {
                    info: msg.url_info.to_snapshot(),
                    sender: msg.sender.to_snapshot(),
                    responder: msg.invoker.to_owned(),
                },
            );
        });
    }

    if hooks.rtsp_auth {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_rtsp_auth(move |msg| {
            emit_event(
                &tx,
                &dropped,
                ZlmEvent::RtspAuth {
                    info: msg.url_info.to_snapshot(),
                    realm: msg.realm,
                    user_name: msg.user_name,
                    must_no_encrypt: msg.must_no_encrypt,
                    sender: msg.sender.to_snapshot(),
                    responder: msg.invoker.to_owned(),
                },
            );
        });
    }

    if hooks.shell_login {
        let tx = event_tx.clone();
        let dropped = Arc::clone(dropped_events);
        events.on_shell_login(move |msg| {
            emit_event(
                &tx,
                &dropped,
                ZlmEvent::ShellLogin {
                    user_name: msg.user_name,
                    passwd: msg.passwd,
                    sender: msg.sender.to_snapshot(),
                    responder: msg.invoker.to_owned(),
                },
            );
        });
    }

    if hooks.log {
        let tx = log_tx.clone();
        let dropped = Arc::clone(dropped_logs);
        events.on_log(move |msg| {
            if tx.try_send(msg).is_err() {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
        });
    }
    previous
}

struct Operations {
    tasks: JoinSet<()>,
    // A canceled waiter cannot cancel an already submitted C operation.
    // Keep its slot occupied until the native callback fires or is freed.
    slots: Arc<Semaphore>,
}

impl Operations {
    fn new(limit: usize) -> Self {
        Self {
            tasks: JoinSet::new(),
            slots: Arc::new(Semaphore::new(limit)),
        }
    }

    fn submit<F>(
        &mut self,
        mut reply: oneshot::Sender<Result<String, ActionError>>,
        operation: impl FnOnce(OwnedSemaphorePermit) -> F + Send + 'static,
    ) where
        F: std::future::Future<Output = Result<String, AsyncError>> + Send + 'static,
    {
        if reply.is_closed() {
            return;
        }
        let Ok(permit) = self.slots.clone().try_acquire_owned() else {
            let _ = reply.send(Err(ActionError::TooManyOperations));
            return;
        };
        self.tasks.spawn(async move {
            tokio::select! {
                biased;
                _ = reply.closed() => {}
                result = operation(permit) => {
                    let _ = reply.send(result.map_err(ActionError::from));
                }
            }
        });
    }
}

// Each instance has its own retry budget. Pending callbacks must never reserve
// a public event slot before the actor has checked the instance ID.
struct Managed<T> {
    slots: Arc<Semaphore>,
    resource: T,
}

impl<T> Drop for Managed<T> {
    fn drop(&mut self) {
        self.slots.close();
    }
}

struct ActorState {
    next_id: u64,
    proxies: HashMap<StreamKey, (u64, Managed<ProxyPlayer>)>,
    pushers: HashMap<PusherKey, (u64, Managed<Pusher>)>,
    rtp_servers: HashMap<String, (u64, RtpServer)>,
    internal_tx: mpsc::UnboundedSender<InternalMsg>,
    event_tx: mpsc::Sender<ZlmEvent>,
    dropped_events: Arc<AtomicU64>,
    operations: Operations,
    // Last field so managed resources drop before global hooks and listeners.
    _guard: ActiveRuntimeGuard,
}

impl ActorState {
    fn next_instance_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn manage<T>(
        &self,
        instance_id: u64,
        resource: T,
    ) -> (Managed<T>, impl Fn(InstanceResult) + Send + Sync + 'static) {
        let internal = self.internal_tx.clone();
        let slots = Arc::new(Semaphore::new(self.event_tx.max_capacity()));
        let managed = Managed {
            slots: slots.clone(),
            resource,
        };
        let dropped = Arc::clone(&self.dropped_events);
        let callback = move |result| match slots.clone().try_acquire_owned() {
            Ok(slot) => {
                let _ = internal.send(InternalMsg::Result {
                    instance_id,
                    result,
                    _slot: slot,
                });
            }
            Err(tokio::sync::TryAcquireError::Closed) => {}
            Err(tokio::sync::TryAcquireError::NoPermits) => {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
        };
        (managed, callback)
    }

    fn handle_internal(&mut self, msg: InternalMsg) {
        match msg {
            InternalMsg::Result {
                instance_id,
                result,
                _slot,
            } => {
                if let Some(event) = result.current_event(instance_id, &self.proxies, &self.pushers)
                {
                    emit_event(&self.event_tx, &self.dropped_events, event);
                }
            }
            InternalMsg::ProxyClosed {
                key,
                instance_id,
                err,
                what,
                sys_err,
            } => {
                if self.proxies.get(&key).map(|(id, _)| *id) == Some(instance_id) {
                    self.proxies.remove(&key);
                    emit_event(
                        &self.event_tx,
                        &self.dropped_events,
                        ZlmEvent::ProxyClosed {
                            key,
                            err,
                            what,
                            sys_err,
                        },
                    );
                }
            }
            InternalMsg::RtpServerDetached {
                stream_id,
                instance_id,
            } => {
                if self.rtp_servers.get(&stream_id).map(|(id, _)| *id) == Some(instance_id) {
                    self.rtp_servers.remove(&stream_id);
                    emit_event(
                        &self.event_tx,
                        &self.dropped_events,
                        ZlmEvent::RtpServerDetached { stream_id },
                    );
                }
            }
            InternalMsg::PusherShutdown {
                key,
                instance_id,
                err_code,
                err_msg,
            } => {
                if self.pushers.get(&key).map(|(id, _)| *id) == Some(instance_id) {
                    self.pushers.remove(&key);
                    emit_event(
                        &self.event_tx,
                        &self.dropped_events,
                        ZlmEvent::PusherShutdown {
                            key,
                            err_code,
                            err_msg,
                        },
                    );
                }
            }
        }
    }

    /// Handles an incoming [`ZlmAction`]; returns `Some(reply)` when shutting down.
    fn handle_action(&mut self, action: ZlmAction) -> Option<oneshot::Sender<()>> {
        match action {
            ZlmAction::StartProxy {
                key,
                url,
                config,
                reply,
            } => {
                if reply.is_closed() {
                    return None;
                }
                if self.proxies.contains_key(&key) {
                    let _ = reply.send(Err(ActionError::AlreadyExists(key.to_string())));
                    return None;
                }
                let mut builder = ProxyPlayerBuilder::new()
                    .vhost(&key.vhost)
                    .app(&key.app)
                    .stream(&key.stream)
                    .hls_enabled(config.hls_enabled)
                    .mp4_enabled(config.mp4_enabled);
                if let Some(retry) = config.retry_count {
                    builder = builder.retry_count(retry);
                }
                if !config.ini_options.is_empty() {
                    let ini = EnvIni::new();
                    for (k, v) in &config.ini_options {
                        ini.set_option(k, v);
                    }
                    builder = builder.ini(ini);
                }
                for (k, v) in &config.options {
                    builder = builder.add_option(k, v);
                }
                let player = builder.build();
                let instance_id = self.next_instance_id();

                let key_res = key.clone();
                let (player, send_result) = self.manage(instance_id, player);
                player.resource.on_play_result(move |err, what, sys_err| {
                    send_result(InstanceResult::Proxy {
                        key: key_res.clone(),
                        err,
                        what,
                        sys_err,
                    });
                });

                let key_close = key.clone();
                let internal_tx = self.internal_tx.clone();
                player.resource.on_close(move |err, what, sys_err| {
                    let _ = internal_tx.send(InternalMsg::ProxyClosed {
                        key: key_close.clone(),
                        instance_id,
                        err,
                        what,
                        sys_err,
                    });
                });

                player.resource.play(&url);
                if reply.send(Ok(())).is_ok() {
                    self.proxies.insert(key, (instance_id, player));
                }
            }
            ZlmAction::StopProxy { key, reply } => {
                let removed = self.proxies.remove(&key).is_some();
                let _ = reply.send(removed);
            }
            ZlmAction::ListProxies { reply } => {
                let _ = reply.send(self.proxies.keys().cloned().collect());
            }
            ZlmAction::StartPusher {
                key,
                url,
                config,
                reply,
            } => {
                if reply.is_closed() {
                    return None;
                }
                if self.pushers.contains_key(&key) {
                    let _ = reply.send(Err(ActionError::AlreadyExists(key.to_string())));
                    return None;
                }
                let pusher = PusherBuilder::new()
                    .schema(&key.schema)
                    .vhost(&key.vhost)
                    .app(&key.app)
                    .stream(&key.stream)
                    .build();
                for (k, v) in &config.options {
                    pusher.set_options(k, v);
                }
                let instance_id = self.next_instance_id();

                let key_res = key.clone();
                let (pusher, send_result) = self.manage(instance_id, pusher);
                pusher.resource.on_result(move |err_code, err_msg| {
                    send_result(InstanceResult::Pusher {
                        key: key_res.clone(),
                        err_code,
                        err_msg,
                    });
                });

                let key_shut = key.clone();
                let internal_tx = self.internal_tx.clone();
                pusher.resource.on_shutdown(move |err_code, err_msg| {
                    let _ = internal_tx.send(InternalMsg::PusherShutdown {
                        key: key_shut.clone(),
                        instance_id,
                        err_code,
                        err_msg,
                    });
                });

                pusher.resource.publish(&url);
                if reply.send(Ok(())).is_ok() {
                    self.pushers.insert(key, (instance_id, pusher));
                }
            }
            ZlmAction::StopPusher { key, reply } => {
                let removed = self.pushers.remove(&key).is_some();
                let _ = reply.send(removed);
            }
            ZlmAction::ListPushers { reply } => {
                let _ = reply.send(self.pushers.keys().cloned().collect());
            }
            ZlmAction::OpenRtpServer {
                stream_id,
                config,
                reply,
            } => {
                if reply.is_closed() {
                    return None;
                }
                if self.rtp_servers.contains_key(&stream_id) {
                    let _ = reply.send(Err(ActionError::AlreadyExists(stream_id)));
                    return None;
                }
                let server = RtpServerBuilder::new(&stream_id)
                    .port(config.port)
                    .tcp_mode(config.tcp_mode)
                    .vhost(&config.vhost)
                    .app(&config.app)
                    .multiplex(config.multiplex)
                    .build();
                let port = server.bind_port();
                let instance_id = self.next_instance_id();
                let sid_detach = stream_id.clone();
                let internal_tx = self.internal_tx.clone();
                server.on_detach(move || {
                    let _ = internal_tx.send(InternalMsg::RtpServerDetached {
                        stream_id: sid_detach.clone(),
                        instance_id,
                    });
                });
                if reply.send(Ok(port)).is_ok() {
                    self.rtp_servers.insert(stream_id, (instance_id, server));
                }
            }
            ZlmAction::CloseRtpServer { stream_id, reply } => {
                let removed = self.rtp_servers.remove(&stream_id).is_some();
                let _ = reply.send(removed);
            }
            ZlmAction::ListRtpServers { reply } => {
                let list = self
                    .rtp_servers
                    .iter()
                    .map(|(sid, (_, srv))| (sid.clone(), srv.bind_port()))
                    .collect();
                let _ = reply.send(list);
            }
            ZlmAction::CloseSource {
                key,
                schema,
                force,
                reply,
            } => {
                let schema_str = schema.as_deref().unwrap_or("");
                let mut closed = false;
                MediaSource::find(
                    schema_str,
                    &key.vhost,
                    &key.app,
                    &key.stream,
                    false,
                    |src| {
                        if let Some(src) = src {
                            closed = src.close(force);
                        }
                    },
                );
                let _ = reply.send(closed);
            }
            ZlmAction::ListSources { filter, reply } => {
                let mut sources = Vec::new();
                MediaSource::for_each(
                    |src| {
                        sources.push(src.to_snapshot());
                    },
                    filter.schema.as_deref(),
                    filter.vhost.as_deref(),
                    filter.app.as_deref(),
                    filter.stream.as_deref(),
                );
                let _ = reply.send(sources);
            }
            ZlmAction::StartRecord {
                record_type,
                key,
                file_path,
                max_seconds,
                reply,
            } => {
                let res = Recorder::start(
                    record_type,
                    &key.vhost,
                    &key.app,
                    &key.stream,
                    &file_path,
                    max_seconds,
                );
                let _ = reply.send(res);
            }
            ZlmAction::StopRecord {
                record_type,
                key,
                reply,
            } => {
                let res = Recorder::stop(record_type, &key.vhost, &key.app, &key.stream);
                let _ = reply.send(res);
            }
            ZlmAction::IsRecording {
                record_type,
                key,
                reply,
            } => {
                let res = Recorder::is_recording(record_type, &key.vhost, &key.app, &key.stream);
                let _ = reply.send(res);
            }
            ZlmAction::GetStatistic { reply } => {
                self.operations.submit(reply, |permit| {
                    async_api::statistic_with_permit(Some(permit))
                });
            }
            #[cfg(feature = "webrtc")]
            ZlmAction::GetAnswerSdp {
                typ,
                offer,
                url,
                reply,
            } => {
                self.operations.submit(reply, move |permit| async move {
                    async_api::answer_sdp_with_permit(&typ, &offer, &url, Some(permit)).await
                });
            }
            ZlmAction::Shutdown { reply } => return Some(reply),
        }
        None
    }
}

async fn run_actor(
    mut action_rx: mpsc::Receiver<ZlmAction>,
    mut internal_rx: mpsc::UnboundedReceiver<InternalMsg>,
    mut shutdown_rx: watch::Receiver<()>,
    mut state: ActorState,
) {
    let shutdown_reply = loop {
        tokio::select! {
            biased;
            Ok(()) = shutdown_rx.changed() => break None,
            Some(_) = state.operations.tasks.join_next(), if !state.operations.tasks.is_empty() => {}
            Some(internal) = internal_rx.recv() => {
                state.handle_internal(internal);
            }
            maybe_action = action_rx.recv() => {
                match maybe_action {
                    Some(action) => {
                        if let Some(reply) = state.handle_action(action) {
                            break Some(reply);
                        }
                    }
                    None => break None,
                }
            }
        }
    };

    action_rx.close();
    state.operations.tasks.shutdown().await;
    drop(state);
    drop(shutdown_rx);
    if let Some(reply) = shutdown_reply {
        let _ = reply.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_dispatch_distinguishes_full_recovered_and_closed() {
        let (action_tx, mut rx) = mpsc::channel(1);
        let handle = ZlmHandle {
            action_tx,
            shutdown_tx: watch::channel(()).0,
            bound_ports: BoundPorts::default(),
            dropped_events: Arc::default(),
            dropped_logs: Arc::default(),
        };
        let send = || {
            handle.try_dispatch(ZlmAction::ListProxies {
                reply: oneshot::channel().0,
            })
        };
        assert_eq!(send(), Ok(()));
        assert_eq!(send(), Err(ActionError::QueueFull));
        rx.try_recv().unwrap();
        assert_eq!(send(), Ok(()));
        drop(rx);
        assert_eq!(send(), Err(ActionError::RuntimeClosed));
    }

    #[test]
    fn results_require_the_current_instance_even_when_keys_are_reused() {
        let proxy = StreamKey::with_default_vhost("live", "test");
        let pusher = PusherKey::with_default_vhost("rtsp", "live", "test");
        let play = || InstanceResult::Proxy {
            key: proxy.clone(),
            err: 1,
            what: "retry".into(),
            sys_err: 2,
        };
        let publish = || InstanceResult::Pusher {
            key: pusher.clone(),
            err_code: 3,
            err_msg: "failed".into(),
        };
        let mut proxies = HashMap::from([(proxy.clone(), (1, ()))]);
        let mut pushers = HashMap::from([(pusher.clone(), (2, ()))]);
        let late_play = play();
        let late_publish = publish();
        proxies.remove(&proxy);
        pushers.remove(&pusher);
        assert!(play().current_event(1, &proxies, &pushers).is_none());
        assert!(publish().current_event(2, &proxies, &pushers).is_none());
        proxies.insert(proxy.clone(), (3, ()));
        pushers.insert(pusher.clone(), (4, ()));
        assert!(late_play.current_event(1, &proxies, &pushers).is_none());
        assert!(late_publish.current_event(2, &proxies, &pushers).is_none());
        assert!(matches!(play().current_event(3, &proxies, &pushers),
            Some(ZlmEvent::ProxyPlayResult { key, err: 1, what, sys_err: 2 }) if key == proxy && what == "retry"));
        assert!(matches!(publish().current_event(4, &proxies, &pushers),
            Some(ZlmEvent::PusherResult { key, err_code: 3, err_msg }) if key == pusher && err_msg == "failed"));
    }

    #[test]
    fn stale_results_cannot_consume_the_only_event_slot() {
        use crate::test_helpers::{init_zlm, EVENT_LOCK};
        init_zlm();
        let _lock = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (event_tx, mut events) = mpsc::channel(1);
        let (internal_tx, mut internal) = mpsc::unbounded_channel();
        let mut state = ActorState {
            next_id: 2,
            proxies: HashMap::new(),
            pushers: HashMap::new(),
            rtp_servers: HashMap::new(),
            internal_tx,
            event_tx,
            dropped_events: Arc::default(),
            operations: Operations::new(1),
            _guard: ActiveRuntimeGuard {
                _owner: Arc::clone(&EVENT_OWNERS).try_write_owned().unwrap(),
                owns_hooks: false,
                stop_servers: false,
            },
        };
        let key = StreamKey::with_default_vhost("live", "reused");
        let result = |err| InstanceResult::Proxy {
            key: key.clone(),
            err,
            what: String::new(),
            sys_err: 0,
        };
        let player = || {
            ProxyPlayerBuilder::new()
                .vhost(&key.vhost)
                .app(&key.app)
                .stream(&key.stream)
                .build()
        };
        let (old, late) = state.manage(1, player());
        state.proxies.insert(key.clone(), (1, old));
        late(result(1));
        state.proxies.remove(&key);
        let (new, current) = state.manage(2, player());
        state.proxies.insert(key.clone(), (2, new));
        late(result(2));
        current(result(0));
        assert_eq!(internal.len(), 2);
        while let Ok(msg) = internal.try_recv() {
            state.handle_internal(msg);
        }
        assert!(matches!(
            events.try_recv(),
            Ok(ZlmEvent::ProxyPlayResult { err: 0, .. })
        ));
        assert_eq!(state.dropped_events.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn operations_limit_native_work_and_cancel_waiters() {
        let mut ops = Operations::new(1);
        let (started, permit) = oneshot::channel();
        let (reply, waiter) = oneshot::channel();
        ops.submit(reply, |slot| async move {
            started.send(slot).unwrap();
            std::future::pending().await
        });
        // Simulate a native callback retaining the permit after cancellation.
        let native = permit.await.unwrap();
        drop(waiter);
        ops.tasks.join_next().await.unwrap().unwrap();
        let (reply, waiter) = oneshot::channel();
        ops.submit(reply, |_| async { Ok(String::new()) });
        assert_eq!(waiter.await.unwrap(), Err(ActionError::TooManyOperations));
        drop(native);

        let (reply, waiter) = oneshot::channel();
        ops.submit(reply, |_slot| std::future::pending());
        assert_eq!(ops.tasks.len(), 1);
        ops.tasks.shutdown().await;
        assert!(waiter.await.is_err());
        assert!(ops.tasks.is_empty());
    }
}
