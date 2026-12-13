//! Direct Tokio handlers for [`rszlm::event::EVENTS`], independent of the actor.
//!
//! Register from a Tokio runtime with time enabled. Replacing a handler or
//! calling its existing `clear_*` method cancels outstanding futures at their
//! next yield. Do not hold the EVENTS lock across an await.
//!
//! ```no_run
//! use rszlm_tokio_async::{rszlm::event::EVENTS, EventAsyncExt, EventRegistrationError};
//!
//! async fn install() -> Result<(), EventRegistrationError> {
//!     EVENTS.write().unwrap().on_http_request_async(
//!         |req| req.url() == "/ping",
//!         |msg| async move {
//!             tokio::task::yield_now().await;
//!             msg.responder.respond_string(200, &[], "pong");
//!         },
//!     )
//! }
//! ```

use std::{
    fmt,
    future::Future,
    sync::{Arc, LazyLock},
    time::Duration,
};

use rszlm::{
    event::{
        Event, LogMessage, MediaChangedMessage, MediaSendRtpStopMessage, OwnedHttpResponseInvoker,
        OwnedPublishAuthInvoker, OwnedRtspAuthInvoker, OwnedRtspGetRealmInvoker,
    },
    obj::{
        HttpRequestSnapshot, MediaInfoSnapshot, MediaSourceSnapshot, OwnedAuthInvoker,
        OwnedHttpAccessPathInvoker, Parser, RecordInfoSnapshot, SockInfoSnapshot,
    },
};
use tokio::{
    runtime::Handle,
    sync::{watch, RwLock, Semaphore},
};

// Each installed callback shares ownership. The actor needs exclusive access
// before changing global state. Neither side waits while holding EVENTS.
pub(crate) static EVENT_OWNERS: LazyLock<Arc<RwLock<()>>> = LazyLock::new(Default::default);

/// Limits apply independently to each registration. Saturation drops the new
/// message. Dropping an unanswered owned invoker triggers its native fallback.
#[derive(Clone, Copy, Debug)]
pub struct AsyncEventOptions {
    /// Simultaneously scheduled handlers, from 1 through Semaphore::MAX_PERMITS.
    pub max_concurrency: usize,
    /// Cooperative timeout per handler. None disables the timer.
    pub timeout: Option<Duration>,
}

impl Default for AsyncEventOptions {
    fn default() -> Self {
        Self {
            max_concurrency: 64,
            timeout: Some(Duration::from_secs(10)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventRegistrationError {
    NoRuntime,
    ActorActive,
    InvalidConcurrency,
}

impl fmt::Display for EventRegistrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoRuntime => "register async events inside a Tokio runtime",
            Self::ActorActive => "ZlmRuntime owns the global event hooks",
            Self::InvalidConcurrency => "max_concurrency must be in 1..=Semaphore::MAX_PERMITS",
        })
    }
}
impl std::error::Error for EventRegistrationError {}

impl AsyncEventOptions {
    fn dispatcher<M, F, Fut>(
        self,
        handler: F,
    ) -> Result<impl Fn(M) + Send + Sync + 'static, EventRegistrationError>
    where
        M: Send + 'static,
        F: Fn(M) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        if !(1..=Semaphore::MAX_PERMITS).contains(&self.max_concurrency) {
            return Err(EventRegistrationError::InvalidConcurrency);
        }
        let runtime = Handle::try_current().map_err(|_| EventRegistrationError::NoRuntime)?;
        let owner = Arc::clone(&EVENT_OWNERS)
            .try_read_owned()
            .map_err(|_| EventRegistrationError::ActorActive)?;
        let slots = Arc::new(Semaphore::new(self.max_concurrency));
        let handler = Arc::new(handler);
        let (cancel, _) = watch::channel(());
        Ok(move |message| {
            let _owner = &owner;
            let Ok(permit) = slots.clone().try_acquire_owned() else {
                return;
            };
            let handler = handler.clone();
            let mut cancelled = cancel.subscribe();
            runtime.spawn(async move {
                let _permit = permit;
                tokio::select! {
                    biased;
                    _ = cancelled.changed() => {}
                    _ = async {
                        let future = handler(message);
                        if let Some(limit) = self.timeout {
                            let _ = tokio::time::timeout(limit, future).await;
                        } else {
                            future.await;
                        }
                    } => {}
                }
            });
        })
    }
}

pub enum MediaChangedEvent {
    Regist(MediaSourceSnapshot),
    UnRegist(MediaSourceSnapshot),
}

pub struct MediaNotFoundEvent {
    pub info: MediaInfoSnapshot,
    pub sender: SockInfoSnapshot,
}

pub struct FlowReportEvent {
    pub info: MediaInfoSnapshot,
    pub total_bytes: usize,
    pub total_seconds: usize,
    pub is_player: bool,
    pub sender: SockInfoSnapshot,
}

pub struct MediaAuthEvent<R> {
    pub info: MediaInfoSnapshot,
    pub sender: SockInfoSnapshot,
    pub responder: R,
}
pub type MediaPlayEvent = MediaAuthEvent<OwnedAuthInvoker>;
pub type MediaPublishEvent = MediaAuthEvent<OwnedPublishAuthInvoker>;
pub type RtspGetRealmEvent = MediaAuthEvent<OwnedRtspGetRealmInvoker>;

pub struct RtspAuthEvent {
    pub info: MediaInfoSnapshot,
    pub realm: String,
    pub user_name: String,
    pub must_no_encrypt: bool,
    pub sender: SockInfoSnapshot,
    pub responder: OwnedRtspAuthInvoker,
}

pub struct ShellLoginEvent {
    pub user_name: String,
    pub passwd: String,
    pub sender: SockInfoSnapshot,
    pub responder: OwnedAuthInvoker,
}

pub struct HttpRequestEvent {
    pub request: HttpRequestSnapshot,
    pub sender: SockInfoSnapshot,
    pub responder: OwnedHttpResponseInvoker,
}

pub struct HttpAccessEvent {
    pub request: HttpRequestSnapshot,
    pub path: String,
    pub is_dir: bool,
    pub sender: SockInfoSnapshot,
    pub responder: OwnedHttpAccessPathInvoker,
}

/// A borrowed registration target with custom per-handler limits.
pub struct ConfiguredEvents<'a> {
    events: &'a mut Event,
    options: AsyncEventOptions,
}

mod sealed {
    use super::*;
    pub trait Target {
        fn target(&mut self) -> (&mut Event, AsyncEventOptions);
    }
    impl Target for Event {
        fn target(&mut self) -> (&mut Event, AsyncEventOptions) {
            (self, AsyncEventOptions::default())
        }
    }
    impl Target for ConfiguredEvents<'_> {
        fn target(&mut self) -> (&mut Event, AsyncEventOptions) {
            (self.events, self.options)
        }
    }
}

macro_rules! async_hook {
    ($name:ident, $register:ident, $message:ty, |$msg:ident| $owned:expr) => {
        fn $name<F, Fut>(&mut self, handler: F) -> Result<(), EventRegistrationError>
        where
            F: Fn($message) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = ()> + Send + 'static,
        {
            let (events, options) = self.target();
            let dispatch = options.dispatcher(handler)?;
            events.$register(move |$msg| dispatch($owned));
            Ok(())
        }
    };
}

/// Async counterparts to [`Event`] callbacks. Registering replaces the same
/// synchronous or asynchronous hook. Handlers may run concurrently and finish
/// out of order. Use existing synchronous hooks for path rewrites.
pub trait EventAsyncExt: sealed::Target {
    fn with_async_options(&mut self, options: AsyncEventOptions) -> ConfiguredEvents<'_> {
        ConfiguredEvents {
            events: self.target().0,
            options,
        }
    }

    async_hook!(on_log_async, on_log, LogMessage, |m| m);
    async_hook!(
        on_media_send_rtp_stop_async,
        on_media_send_rtp_stop,
        MediaSendRtpStopMessage,
        |m| m
    );
    async_hook!(
        on_media_changed_async,
        on_media_changed,
        MediaChangedEvent,
        |m| match m {
            MediaChangedMessage::Regist(src) => MediaChangedEvent::Regist(src.to_snapshot()),
            MediaChangedMessage::UnRegist(src) =>
                MediaChangedEvent::UnRegist(src.to_unregist_snapshot()),
        }
    );
    async_hook!(
        on_media_no_reader_async,
        on_media_no_reader,
        MediaSourceSnapshot,
        |m| m.sender.to_snapshot()
    );
    async_hook!(
        on_record_mp4_async,
        on_record_mp4,
        RecordInfoSnapshot,
        |m| m.mp4.to_snapshot()
    );
    async_hook!(on_record_ts_async, on_record_ts, RecordInfoSnapshot, |m| {
        m.ts.to_snapshot()
    });
    async_hook!(on_flow_report_async, on_flow_report, FlowReportEvent, |m| {
        FlowReportEvent {
            info: m.url_info.to_snapshot(),
            total_bytes: m.total_bytes,
            total_seconds: m.total_seconds,
            is_player: m.is_player,
            sender: m.sender.to_snapshot(),
        }
    });
    async_hook!(
        on_media_play_async,
        on_media_play_with_invoker,
        MediaPlayEvent,
        |m| MediaPlayEvent {
            info: m.url_info.to_snapshot(),
            sender: m.sender.to_snapshot(),
            responder: m.invoker.to_owned(),
        }
    );
    async_hook!(
        on_media_publish_async,
        on_media_publish,
        MediaPublishEvent,
        |m| MediaPublishEvent {
            info: m.url_info.to_snapshot(),
            sender: m.sender_inner.to_snapshot(),
            responder: m.auth_invoker.to_owned(),
        }
    );
    async_hook!(
        on_rtsp_get_realm_async,
        on_rtsp_get_realm,
        RtspGetRealmEvent,
        |m| RtspGetRealmEvent {
            info: m.url_info.to_snapshot(),
            sender: m.sender.to_snapshot(),
            responder: m.invoker.to_owned(),
        }
    );
    async_hook!(on_rtsp_auth_async, on_rtsp_auth, RtspAuthEvent, |m| {
        RtspAuthEvent {
            info: m.url_info.to_snapshot(),
            realm: m.realm,
            user_name: m.user_name,
            must_no_encrypt: m.must_no_encrypt,
            sender: m.sender.to_snapshot(),
            responder: m.invoker.to_owned(),
        }
    });
    async_hook!(on_shell_login_async, on_shell_login, ShellLoginEvent, |m| {
        ShellLoginEvent {
            user_name: m.user_name,
            passwd: m.passwd,
            sender: m.sender.to_snapshot(),
            responder: m.invoker.to_owned(),
        }
    });
    async_hook!(on_http_access_async, on_http_access, HttpAccessEvent, |m| {
        HttpAccessEvent {
            request: m.parser.to_snapshot(),
            path: m.path,
            is_dir: m.is_dir,
            sender: m.sender.to_snapshot(),
            responder: m.invoker.to_owned(),
        }
    });

    /// Return `close` to ZLM immediately while delivering the notification asynchronously.
    fn on_media_not_found_async<F, Fut>(
        &mut self,
        close: bool,
        handler: F,
    ) -> Result<(), EventRegistrationError>
    where
        F: Fn(MediaNotFoundEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let (events, options) = self.target();
        let dispatch = options.dispatcher(handler)?;
        events.on_media_not_found(move |m| {
            dispatch(MediaNotFoundEvent {
                info: m.url_info.to_snapshot(),
                sender: m.sock_info.to_snapshot(),
            });
            close
        });
        Ok(())
    }

    /// The matcher runs synchronously on the native thread. Only matched requests
    /// are consumed. An unanswered matched request receives the HTTP 500 fallback.
    fn on_http_request_async<F, Fut>(
        &mut self,
        matches: impl Fn(&Parser<'_>) -> bool + Send + Sync + 'static,
        handler: F,
    ) -> Result<(), EventRegistrationError>
    where
        F: Fn(HttpRequestEvent) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let (events, options) = self.target();
        let dispatch = options.dispatcher(handler)?;
        events.on_http_request(move |m| {
            if !matches(&m.parser) {
                return false;
            }
            dispatch(HttpRequestEvent {
                request: m.parser.to_snapshot(),
                sender: m.sender.to_snapshot(),
                responder: m.invoker.to_owned(),
            });
            true
        });
        Ok(())
    }
}

impl EventAsyncExt for Event {}
impl EventAsyncExt for ConfiguredEvents<'_> {}
