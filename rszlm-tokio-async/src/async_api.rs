//! Tokio async wrappers over ZLMediaKit callback APIs.

use std::{
    collections::HashMap,
    fmt,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit};

use rszlm::{
    frame::Frame,
    httpclient::{HttpDownloader, HttpRequester},
    init::{self, EnvIni},
    media::{Media, RtpSendConType},
    obj::{Track, TrackDelegateTag},
    server::RtpServer,
    thread::EventThread,
};
#[cfg(feature = "webrtc")]
use rszlm::{player::ProxyPlayer, webrtc};

/// Error returned by one-shot async ZLMediaKit operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsyncError {
    /// The underlying callback was dropped before sending a result.
    Canceled,
    /// ZLMediaKit returned a non-zero error code.
    Zlm { code: i32, message: String },
    /// ZLMediaKit returned both an application code and a system errno.
    System {
        code: i32,
        message: String,
        sys_err: i32,
    },
    /// Free-form error message from ZLMediaKit (e.g. WebRTC signaling/SDP).
    Message(String),
}

impl fmt::Display for AsyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AsyncError::Canceled => write!(f, "async ZLMediaKit operation canceled"),
            AsyncError::Zlm { code, message } => {
                write!(f, "ZLMediaKit error {code}: {message}")
            }
            AsyncError::System {
                code,
                message,
                sys_err,
            } => write!(f, "ZLMediaKit error {code} (sys_err={sys_err}): {message}"),
            AsyncError::Message(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for AsyncError {}

/// Owned HTTP response returned by [`http_request`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponseSnapshot {
    pub status: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// Queries ZLMediaKit memory and object statistics asynchronously.
pub async fn get_statistic() -> Result<String, AsyncError> {
    statistic_with_permit(None).await
}

pub(crate) async fn statistic_with_permit(
    permit: Option<OwnedSemaphorePermit>,
) -> Result<String, AsyncError> {
    let (tx, rx) = oneshot::channel();
    let mut tx = Some((tx, permit));
    init::get_statistic(move |dump| {
        if let Some((tx, _permit)) = tx.take() {
            let _ = tx.send(dump);
        }
    });
    rx.await.map_err(|_| AsyncError::Canceled)
}

/// Runs `f` on `thread` and awaits its return value without blocking the caller's thread.
pub async fn spawn_on_thread<F, R>(thread: &EventThread<'_>, f: F) -> Result<R, AsyncError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let (tx, rx) = oneshot::channel();
    thread.async_do(move || {
        let _ = tx.send(f());
    });
    rx.await.map_err(|_| AsyncError::Canceled)
}

/// Runs `f` on `thread` after `delay_ms` milliseconds and awaits its return value.
pub async fn spawn_on_thread_delay<F, R>(
    thread: &EventThread<'_>,
    delay_ms: usize,
    f: F,
) -> Result<R, AsyncError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let (tx, rx) = oneshot::channel();
    thread.async_do_delay(delay_ms, move || {
        let _ = tx.send(f());
    });
    rx.await.map_err(|_| AsyncError::Canceled)
}

/// Starts PS-RTP forwarding on `media` and awaits the initial result (`local_port`).
pub async fn media_start_send_rtp(
    media: &Media,
    dst_url: &str,
    dst_port: u16,
    ssrc: &str,
    con_type: RtpSendConType,
    options: Option<&EnvIni>,
) -> Result<u16, AsyncError> {
    let (tx, rx) = oneshot::channel();
    let mut tx = Some(tx);
    media.start_send_rtp(
        dst_url,
        dst_port,
        ssrc,
        con_type,
        options,
        move |local_port, err, msg| {
            if let Some(tx) = tx.take() {
                if err == 0 {
                    let _ = tx.send(Ok(local_port));
                } else {
                    let _ = tx.send(Err(AsyncError::Zlm {
                        code: err,
                        message: msg,
                    }));
                }
            }
        },
    );
    rx.await.map_err(|_| AsyncError::Canceled)?
}

/// Initiates a TCP active-mode connection on `server` and awaits the connection result.
pub async fn rtp_server_connect(
    server: &RtpServer,
    url: &str,
    dst_port: u16,
) -> Result<(), AsyncError> {
    let (tx, rx) = oneshot::channel();
    let mut tx = Some(tx);
    server.connect(url, dst_port, move |err, what, sys_err| {
        if let Some(tx) = tx.take() {
            if err == 0 {
                let _ = tx.send(Ok(()));
            } else {
                let _ = tx.send(Err(AsyncError::System {
                    code: err,
                    message: what,
                    sys_err,
                }));
            }
        }
    });
    rx.await.map_err(|_| AsyncError::Canceled)?
}

/// Executes an HTTP/HTTPS request using `requester` and awaits a snapshot of the response.
pub async fn http_request(
    requester: &mut HttpRequester,
    url: &str,
    timeout_second: f32,
) -> Result<HttpResponseSnapshot, AsyncError> {
    let (tx, rx) = oneshot::channel();
    let mut tx = Some(tx);
    requester.on_complete(move |code, err_msg| {
        if let Some(tx) = tx.take() {
            let _ = tx.send((code, err_msg));
        }
    });
    requester.start(url, timeout_second);
    let (code, err_msg) = rx.await.map_err(|_| AsyncError::Canceled)?;
    if code != 0 {
        return Err(AsyncError::Zlm {
            code,
            message: err_msg,
        });
    }
    Ok(HttpResponseSnapshot {
        status: requester.response_status(),
        headers: requester.response().headers(),
        body: requester.response_body(),
    })
}

/// Downloads `url` to `file_path` using `downloader` and awaits completion.
pub async fn http_download(
    downloader: &HttpDownloader,
    url: &str,
    file_path: &str,
) -> Result<String, AsyncError> {
    let (tx, rx) = oneshot::channel();
    let mut tx = Some(tx);
    downloader.start(url, file_path, move |code, err_msg, saved_path| {
        if let Some(tx) = tx.take() {
            if code == 0 {
                let _ = tx.send(Ok(saved_path));
            } else {
                let _ = tx.send(Err(AsyncError::Zlm {
                    code,
                    message: err_msg,
                }));
            }
        }
    });
    rx.await.map_err(|_| AsyncError::Canceled)?
}

/// Generates a WebRTC answer SDP asynchronously.
#[cfg(feature = "webrtc")]
pub async fn get_answer_sdp(typ: &str, offer: &str, url: &str) -> Result<String, AsyncError> {
    answer_sdp_with_permit(typ, offer, url, None).await
}

#[cfg(feature = "webrtc")]
pub(crate) async fn answer_sdp_with_permit(
    typ: &str,
    offer: &str,
    url: &str,
    permit: Option<OwnedSemaphorePermit>,
) -> Result<String, AsyncError> {
    let (tx, rx) = oneshot::channel();
    let tx = std::sync::Mutex::new(Some((tx, permit)));
    webrtc::get_answer_sdp(
        Box::new(move |answer, err| {
            if let Some((tx, _permit)) = tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let res = match (answer, err) {
                    (Some(sdp), _) => Ok(sdp),
                    (None, Some(e)) => Err(AsyncError::Message(e)),
                    (None, None) => Err(AsyncError::Canceled),
                };
                let _ = tx.send(res);
            }
        }),
        typ,
        offer,
        url,
    );
    rx.await.map_err(|_| AsyncError::Canceled)?
}

/// Registers a WebRTC room keeper and awaits the assigned `room_key`.
#[cfg(feature = "webrtc")]
pub async fn add_room_keeper(
    room_id: &str,
    server_host: &str,
    server_port: u16,
    ssl: bool,
) -> Result<String, AsyncError> {
    let (tx, rx) = oneshot::channel();
    let mut tx = Some(tx);
    webrtc::add_room_keeper(
        room_id,
        server_host,
        server_port,
        ssl,
        move |room_key, err| {
            if let Some(tx) = tx.take() {
                let res = match (room_key, err) {
                    (Some(key), None) => Ok(key),
                    (_, Some(e)) => Err(AsyncError::Message(e)),
                    (None, None) => Err(AsyncError::Canceled),
                };
                let _ = tx.send(res);
            }
        },
    );
    rx.await.map_err(|_| AsyncError::Canceled)?
}

/// Unregisters a WebRTC room keeper by `room_key`.
#[cfg(feature = "webrtc")]
pub async fn del_room_keeper(room_key: &str) -> Result<Option<String>, AsyncError> {
    let (tx, rx) = oneshot::channel();
    let mut tx = Some(tx);
    webrtc::del_room_keeper(room_key, move |key, err| {
        if let Some(tx) = tx.take() {
            let res = match err {
                Some(e) => Err(AsyncError::Message(e)),
                None => Ok(key),
            };
            let _ = tx.send(res);
        }
    });
    rx.await.map_err(|_| AsyncError::Canceled)?
}

/// Queries WebRTC transport info JSON for a [`ProxyPlayer`].
#[cfg(feature = "webrtc")]
pub async fn get_proxy_player_info(player: &ProxyPlayer) -> Result<String, AsyncError> {
    let (tx, rx) = oneshot::channel();
    // Keep waiting futures out of the native queue. A canceled waiter can
    // disappear immediately, but a submitted query owns the gate until callback.
    static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let guard = GATE.lock().await;
    webrtc::get_proxy_player_info(player, move |res| {
        drop(guard);
        let _ = tx.send(res.map_err(AsyncError::Message));
    });
    rx.await.map_err(|_| AsyncError::Canceled)?
}

/// Non-blocking frame subscription on a [`Track`] backed by a bounded channel.
///
/// If the consumer lags behind, incoming frames are dropped via `try_send` and counted
/// in [`dropped_count`](FrameStream::dropped_count) rather than blocking ZLMediaKit's poller thread.
pub struct FrameStream {
    rx: mpsc::Receiver<Frame>,
    track: Track,
    tag: Option<TrackDelegateTag>,
    dropped: Arc<AtomicU64>,
}

impl FrameStream {
    /// Subscribes to frames emitted by `track` with a bounded channel of `capacity.max(1)`.
    pub fn subscribe(track: &Track, capacity: usize) -> Self {
        let (tx, rx) = mpsc::channel(capacity.max(1));
        let dropped = Arc::new(AtomicU64::new(0));
        let dropped_cb = Arc::clone(&dropped);
        let tag = track.add_delegate(move |frame| {
            if tx.try_send(frame).is_err() {
                dropped_cb.fetch_add(1, Ordering::Relaxed);
            }
        });
        Self {
            rx,
            track: track.clone(),
            tag: Some(tag),
            dropped,
        }
    }

    pub async fn recv(&mut self) -> Option<Frame> {
        self.rx.recv().await
    }

    pub fn try_recv(&mut self) -> Result<Frame, mpsc::error::TryRecvError> {
        self.rx.try_recv()
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl Drop for FrameStream {
    fn drop(&mut self) {
        if let Some(tag) = self.tag.take() {
            self.track.del_delegate(tag);
        }
    }
}
