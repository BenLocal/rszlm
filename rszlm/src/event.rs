use core::str;
use rszlm_sys::*;
use std::{
    ffi::CString,
    marker::PhantomData,
    ptr,
    sync::{Arc, LazyLock, RwLock},
};

use crate::{
    const_ptr_to_string, const_str_to_ptr,
    init::EnvIni,
    obj::{
        AuthInvoker, Buffer, HttpAccessPathInvoker, HttpBody, MediaInfo, MediaSource, Parser,
        RecordInfo, RtcTransport, SockInfo,
    },
};

pub static EVENTS: LazyLock<RwLock<Event>> = LazyLock::new(|| RwLock::new(Event::new()));

type MediaChangedCb = Arc<dyn for<'a> Fn(MediaChangedMessage<'a>) + Sync + Send>;
type MediaPublishCb = Arc<dyn for<'a> Fn(MediaPublishMessage<'a>) + Sync + Send>;
type MediaNotFoundCb = Arc<dyn for<'a> Fn(MediaNotFoundMessage<'a>) -> bool + Sync + Send>;
type MediaPlayCb = Arc<dyn for<'a> Fn(MediaPlayMessage<'a>) -> anyhow::Result<()> + Sync + Send>;
type MediaPlayWithInvokerCb = Arc<dyn for<'a> Fn(MediaPlayAuthMessage<'a>) + Sync + Send>;
type MediaNoReaderCb = Arc<dyn for<'a> Fn(MediaNoReaderMessage<'a>) + Sync + Send>;
type HttpRequestCb = Arc<dyn for<'a> Fn(HttpRequestMessage<'a>) -> bool + Sync + Send>;
type HttpAccessCb = Arc<dyn for<'a> Fn(HttpAccessMessage<'a>) + Sync + Send>;
type HttpBeforeAccessCb = Arc<dyn for<'a> Fn(HttpBeforeRequestMessage<'a>) -> String + Sync + Send>;
type RtspGetRealmCb = Arc<dyn for<'a> Fn(RtspGetRealmMessage<'a>) + Sync + Send>;
type RtspAuthCb = Arc<dyn for<'a> Fn(RtspAuthMessage<'a>) + Sync + Send>;
type RecordMp4Cb = Arc<dyn for<'a> Fn(RecordMp4Message<'a>) + Sync + Send>;
type RecordTsCb = Arc<dyn for<'a> Fn(RecordTsMessage<'a>) + Sync + Send>;
type ShellLoginCb = Arc<dyn for<'a> Fn(ShellLoginMessage<'a>) + Sync + Send>;
type FlowReportCb = Arc<dyn for<'a> Fn(FlowReportMessage<'a>) + Sync + Send>;
type LogCb = Arc<dyn Fn(LogMessage) + Sync + Send>;
type MediaSendRtpStopCb = Arc<dyn Fn(MediaSendRtpStopMessage) + Sync + Send>;
type RtcSctpStateCb = Arc<dyn for<'a> Fn(RtcSctpStateMessage<'a>) + Sync + Send>;

#[derive(Default)]
pub struct Event {
    inner: mk_events,
    on_media_changed: Option<MediaChangedCb>,
    on_media_publish: Option<MediaPublishCb>,
    on_media_not_found: Option<MediaNotFoundCb>,
    on_media_play: Option<MediaPlayCb>,
    on_media_play_with_invoker: Option<MediaPlayWithInvokerCb>,
    on_media_no_reader: Option<MediaNoReaderCb>,
    on_http_request: Option<HttpRequestCb>,
    on_http_access: Option<HttpAccessCb>,
    on_http_before_access: Option<HttpBeforeAccessCb>,
    on_rtsp_get_realm: Option<RtspGetRealmCb>,
    on_rtsp_auth: Option<RtspAuthCb>,
    on_record_mp4: Option<RecordMp4Cb>,
    on_record_ts: Option<RecordTsCb>,
    on_shell_login: Option<ShellLoginCb>,
    on_flow_report: Option<FlowReportCb>,
    on_log: Option<LogCb>,
    on_media_send_rtp_stop: Option<MediaSendRtpStopCb>,
    on_rtc_sctp_connecting: Option<RtcSctpStateCb>,
    on_rtc_sctp_connected: Option<RtcSctpStateCb>,
    on_rtc_sctp_failed: Option<RtcSctpStateCb>,
    on_rtc_sctp_closed: Option<RtcSctpStateCb>,
    on_rtc_sctp_send: Option<RtcSctpStateCb>,
    on_rtc_sctp_received: Option<RtcSctpStateCb>,
}

impl Event {
    fn new() -> Self {
        Event {
            ..Default::default()
        }
    }

    fn subscribe(&mut self) {
        // ZLM checks on_mk_log, formats the message, then loads the pointer
        // again on its logger thread. Keep the trampoline installed across
        // hook changes and switch only the Rust callback under EVENTS.
        self.inner.on_mk_log = Some(on_mk_log);
        unsafe { mk_events_listen(&self.inner as *const mk_events) }
    }

    /// Reinstalls callbacks previously saved with `std::mem::take` on `EVENTS`.
    pub fn restore(&mut self, previous: Self) {
        *self = previous;
        self.subscribe();
    }

    /// Clears all Rust callbacks. The native log trampoline stays installed.
    pub fn clear_all(&mut self) {
        *self = Self::new();
        self.subscribe();
    }

    pub fn on_media_changed(
        &mut self,
        cb: impl for<'a> Fn(MediaChangedMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_media_changed = Some(Arc::new(cb));
        self.inner.on_mk_media_changed = Some(on_mk_media_changed);
        self.subscribe();
    }

    pub fn clear_media_changed(&mut self) {
        self.on_media_changed = None;
        self.inner.on_mk_media_changed = None;
        self.subscribe();
    }

    pub fn on_media_publish(
        &mut self,
        cb: impl for<'a> Fn(MediaPublishMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_media_publish = Some(Arc::new(cb));
        self.inner.on_mk_media_publish = Some(on_mk_media_publish);
        self.subscribe();
    }

    pub fn clear_media_publish(&mut self) {
        self.on_media_publish = None;
        self.inner.on_mk_media_publish = None;
        self.subscribe();
    }

    /// Registers the stream-not-found hook.
    ///
    /// Return `true` (`1`) to close the player immediately, or `false` (`0`) to
    /// wait for the stream to be registered (e.g. via an on-demand proxy pull).
    pub fn on_media_not_found(
        &mut self,
        cb: impl for<'a> Fn(MediaNotFoundMessage<'a>) -> bool + Sync + Send + 'static,
    ) {
        self.on_media_not_found = Some(Arc::new(cb));
        self.inner.on_mk_media_not_found = Some(on_mk_media_not_found);
        self.subscribe();
    }

    pub fn clear_media_not_found(&mut self) {
        self.on_media_not_found = None;
        self.inner.on_mk_media_not_found = None;
        self.subscribe();
    }

    pub fn on_media_no_reader(
        &mut self,
        cb: impl for<'a> Fn(MediaNoReaderMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_media_no_reader = Some(Arc::new(cb));
        self.inner.on_mk_media_no_reader = Some(on_mk_media_no_reader);
        self.subscribe();
    }

    pub fn clear_media_no_reader(&mut self) {
        self.on_media_no_reader = None;
        self.inner.on_mk_media_no_reader = None;
        self.subscribe();
    }

    pub fn on_media_play(
        &mut self,
        cb: impl for<'a> Fn(MediaPlayMessage<'a>) -> anyhow::Result<()> + Sync + Send + 'static,
    ) {
        self.on_media_play = Some(Arc::new(cb));
        self.on_media_play_with_invoker = None;
        self.inner.on_mk_media_play = Some(on_mk_media_play);
        self.subscribe();
    }

    /// Registers a play-auth handler that receives the raw [`AuthInvoker`] (which can
    /// be cloned via [`AuthInvoker::to_owned`] to reply asynchronously off-thread).
    pub fn on_media_play_with_invoker(
        &mut self,
        cb: impl for<'a> Fn(MediaPlayAuthMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_media_play_with_invoker = Some(Arc::new(cb));
        self.on_media_play = None;
        self.inner.on_mk_media_play = Some(on_mk_media_play);
        self.subscribe();
    }

    pub fn clear_media_play(&mut self) {
        self.on_media_play = None;
        self.on_media_play_with_invoker = None;
        self.inner.on_mk_media_play = None;
        self.subscribe();
    }

    pub fn on_http_request(
        &mut self,
        cb: impl for<'a> Fn(HttpRequestMessage<'a>) -> bool + Sync + Send + 'static,
    ) {
        self.on_http_request = Some(Arc::new(cb));
        self.inner.on_mk_http_request = Some(on_mk_http_request);
        self.subscribe();
    }

    pub fn clear_http_request(&mut self) {
        self.on_http_request = None;
        self.inner.on_mk_http_request = None;
        self.subscribe();
    }

    pub fn on_http_before_access(
        &mut self,
        cb: impl for<'a> Fn(HttpBeforeRequestMessage<'a>) -> String + Sync + Send + 'static,
    ) {
        self.on_http_before_access = Some(Arc::new(cb));
        self.inner.on_mk_http_before_access = Some(on_mk_http_before_access);
        self.subscribe();
    }

    pub fn clear_http_before_access(&mut self) {
        self.on_http_before_access = None;
        self.inner.on_mk_http_before_access = None;
        self.subscribe();
    }

    /// HTTP file-server access control event: call allow/deny on
    /// [`HttpAccessMessage::invoker`] to authorize or reject the request.
    pub fn on_http_access(
        &mut self,
        cb: impl for<'a> Fn(HttpAccessMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_http_access = Some(Arc::new(cb));
        self.inner.on_mk_http_access = Some(on_mk_http_access);
        self.subscribe();
    }

    pub fn clear_http_access(&mut self) {
        self.on_http_access = None;
        self.inner.on_mk_http_access = None;
        self.subscribe();
    }

    pub fn on_rtsp_get_realm(
        &mut self,
        cb: impl for<'a> Fn(RtspGetRealmMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_rtsp_get_realm = Some(Arc::new(cb));
        self.inner.on_mk_rtsp_get_realm = Some(on_mk_rtsp_get_realm);
        self.subscribe();
    }

    pub fn clear_rtsp_get_realm(&mut self) {
        self.on_rtsp_get_realm = None;
        self.inner.on_mk_rtsp_get_realm = None;
        self.subscribe();
    }

    pub fn on_rtsp_auth(
        &mut self,
        cb: impl for<'a> Fn(RtspAuthMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_rtsp_auth = Some(Arc::new(cb));
        self.inner.on_mk_rtsp_auth = Some(on_mk_rtsp_auth);
        self.subscribe();
    }

    pub fn clear_rtsp_auth(&mut self) {
        self.on_rtsp_auth = None;
        self.inner.on_mk_rtsp_auth = None;
        self.subscribe();
    }

    pub fn on_record_mp4(
        &mut self,
        cb: impl for<'a> Fn(RecordMp4Message<'a>) + Sync + Send + 'static,
    ) {
        self.on_record_mp4 = Some(Arc::new(cb));
        self.inner.on_mk_record_mp4 = Some(on_mk_record_mp4);
        self.subscribe();
    }

    pub fn clear_record_mp4(&mut self) {
        self.on_record_mp4 = None;
        self.inner.on_mk_record_mp4 = None;
        self.subscribe();
    }

    pub fn on_record_ts(
        &mut self,
        cb: impl for<'a> Fn(RecordTsMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_record_ts = Some(Arc::new(cb));
        self.inner.on_mk_record_ts = Some(on_mk_record_ts);
        self.subscribe();
    }

    pub fn clear_record_ts(&mut self) {
        self.on_record_ts = None;
        self.inner.on_mk_record_ts = None;
        self.subscribe();
    }

    pub fn on_shell_login(
        &mut self,
        cb: impl for<'a> Fn(ShellLoginMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_shell_login = Some(Arc::new(cb));
        self.inner.on_mk_shell_login = Some(on_mk_shell_login);
        self.subscribe();
    }

    pub fn clear_shell_login(&mut self) {
        self.on_shell_login = None;
        self.inner.on_mk_shell_login = None;
        self.subscribe();
    }

    pub fn on_flow_report(
        &mut self,
        cb: impl for<'a> Fn(FlowReportMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_flow_report = Some(Arc::new(cb));
        self.inner.on_mk_flow_report = Some(on_mk_flow_report);
        self.subscribe();
    }

    pub fn clear_flow_report(&mut self) {
        self.on_flow_report = None;
        self.inner.on_mk_flow_report = None;
        self.subscribe();
    }

    pub fn on_log(&mut self, cb: impl Fn(LogMessage) + Sync + Send + 'static) {
        self.on_log = Some(Arc::new(cb));
        self.subscribe();
    }

    pub fn clear_log(&mut self) {
        self.on_log = None;
        self.subscribe();
    }

    pub fn on_media_send_rtp_stop(
        &mut self,
        cb: impl Fn(MediaSendRtpStopMessage) + Sync + Send + 'static,
    ) {
        self.on_media_send_rtp_stop = Some(Arc::new(cb));
        self.inner.on_mk_media_send_rtp_stop = Some(on_mk_media_send_rtp_stop);
        self.subscribe();
    }

    pub fn clear_media_send_rtp_stop(&mut self) {
        self.on_media_send_rtp_stop = None;
        self.inner.on_mk_media_send_rtp_stop = None;
        self.subscribe();
    }

    pub fn on_rtc_sctp_connecting(
        &mut self,
        cb: impl for<'a> Fn(RtcSctpStateMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_rtc_sctp_connecting = Some(Arc::new(cb));
        self.inner.on_mk_rtc_sctp_connecting = Some(on_mk_rtc_sctp_connecting);
        self.subscribe();
    }

    pub fn clear_rtc_sctp_connecting(&mut self) {
        self.on_rtc_sctp_connecting = None;
        self.inner.on_mk_rtc_sctp_connecting = None;
        self.subscribe();
    }

    pub fn on_rtc_sctp_connected(
        &mut self,
        cb: impl for<'a> Fn(RtcSctpStateMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_rtc_sctp_connected = Some(Arc::new(cb));
        self.inner.on_mk_rtc_sctp_connected = Some(on_mk_rtc_sctp_connected);
        self.subscribe();
    }

    pub fn clear_rtc_sctp_connected(&mut self) {
        self.on_rtc_sctp_connected = None;
        self.inner.on_mk_rtc_sctp_connected = None;
        self.subscribe();
    }

    pub fn on_rtc_sctp_closed(
        &mut self,
        cb: impl for<'a> Fn(RtcSctpStateMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_rtc_sctp_closed = Some(Arc::new(cb));
        self.inner.on_mk_rtc_sctp_closed = Some(on_mk_rtc_sctp_closed);
        self.subscribe();
    }

    pub fn clear_rtc_sctp_closed(&mut self) {
        self.on_rtc_sctp_closed = None;
        self.inner.on_mk_rtc_sctp_closed = None;
        self.subscribe();
    }

    pub fn on_rtc_sctp_send(
        &mut self,
        cb: impl for<'a> Fn(RtcSctpStateMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_rtc_sctp_send = Some(Arc::new(cb));
        self.inner.on_mk_rtc_sctp_send = Some(on_mk_rtc_sctp_send);
        self.subscribe();
    }

    pub fn clear_rtc_sctp_send(&mut self) {
        self.on_rtc_sctp_send = None;
        self.inner.on_mk_rtc_sctp_send = None;
        self.subscribe();
    }

    pub fn on_rtc_sctp_received(
        &mut self,
        cb: impl for<'a> Fn(RtcSctpStateMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_rtc_sctp_received = Some(Arc::new(cb));
        self.inner.on_mk_rtc_sctp_received = Some(on_mk_rtc_sctp_received);
        self.subscribe();
    }

    pub fn clear_rtc_sctp_received(&mut self) {
        self.on_rtc_sctp_received = None;
        self.inner.on_mk_rtc_sctp_received = None;
        self.subscribe();
    }

    pub fn on_rtc_sctp_failed(
        &mut self,
        cb: impl for<'a> Fn(RtcSctpStateMessage<'a>) + Sync + Send + 'static,
    ) {
        self.on_rtc_sctp_failed = Some(Arc::new(cb));
        self.inner.on_mk_rtc_sctp_failed = Some(on_mk_rtc_sctp_failed);
        self.subscribe();
    }

    pub fn clear_rtc_sctp_failed(&mut self) {
        self.on_rtc_sctp_failed = None;
        self.inner.on_mk_rtc_sctp_failed = None;
        self.subscribe();
    }
}

pub enum RtcSctpStateMessage<'a> {
    Connecting(RtcTransport<'a>),
    Connected(RtcTransport<'a>),
    Closed(RtcTransport<'a>),
    Failed(RtcTransport<'a>),
    Send(RtcTransport<'a>, Vec<u8>),
    Received(RtcTransport<'a>, u16, u32, Vec<u8>),
}

extern "C" fn on_mk_rtc_sctp_failed(rtc_transport: mk_rtc_transport) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_rtc_sctp_failed
            .clone();
        if let Some(cb) = cb {
            cb(RtcSctpStateMessage::Failed(unsafe {
                RtcTransport::from_raw(rtc_transport)
            }));
        }
    });
}

extern "C" fn on_mk_rtc_sctp_received(
    rtc_transport: mk_rtc_transport,
    stream_id: u16,
    ppid: u32,
    msg: *const u8,
    len: usize,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_rtc_sctp_received
            .clone();
        if let Some(cb) = cb {
            let data = if msg.is_null() || len == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(msg, len) }
            };
            cb(RtcSctpStateMessage::Received(
                unsafe { RtcTransport::from_raw(rtc_transport) },
                stream_id,
                ppid,
                data.to_vec(),
            ));
        }
    });
}

extern "C" fn on_mk_rtc_sctp_send(rtc_transport: mk_rtc_transport, msg: *const u8, len: usize) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_rtc_sctp_send
            .clone();
        if let Some(cb) = cb {
            let data = if msg.is_null() || len == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(msg, len) }
            };
            cb(RtcSctpStateMessage::Send(
                unsafe { RtcTransport::from_raw(rtc_transport) },
                data.to_vec(),
            ));
        }
    });
}

extern "C" fn on_mk_rtc_sctp_closed(rtc_transport: mk_rtc_transport) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_rtc_sctp_closed
            .clone();
        if let Some(cb) = cb {
            cb(RtcSctpStateMessage::Closed(unsafe {
                RtcTransport::from_raw(rtc_transport)
            }));
        }
    });
}

extern "C" fn on_mk_rtc_sctp_connected(rtc_transport: mk_rtc_transport) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_rtc_sctp_connected
            .clone();
        if let Some(cb) = cb {
            cb(RtcSctpStateMessage::Connected(unsafe {
                RtcTransport::from_raw(rtc_transport)
            }));
        }
    });
}

extern "C" fn on_mk_rtc_sctp_connecting(rtc_transport: mk_rtc_transport) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_rtc_sctp_connecting
            .clone();
        if let Some(cb) = cb {
            cb(RtcSctpStateMessage::Connecting(unsafe {
                RtcTransport::from_raw(rtc_transport)
            }));
        }
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaSendRtpStopMessage {
    pub vhost: String,
    pub app: String,
    pub stream: String,
    pub ssrc: String,
    pub err: i32,
    pub msg: String,
}

extern "C" fn on_mk_media_send_rtp_stop(
    vhost: *const ::std::os::raw::c_char,
    app: *const ::std::os::raw::c_char,
    stream: *const ::std::os::raw::c_char,
    ssrc: *const ::std::os::raw::c_char,
    err: ::std::os::raw::c_int,
    msg: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_media_send_rtp_stop
            .clone();
        if let Some(cb) = cb {
            let (vhost, app, stream, ssrc, err, msg) = unsafe {
                (
                    const_ptr_to_string!(vhost),
                    const_ptr_to_string!(app),
                    const_ptr_to_string!(stream),
                    const_ptr_to_string!(ssrc),
                    err,
                    const_ptr_to_string!(msg),
                )
            };

            cb(MediaSendRtpStopMessage {
                vhost,
                app,
                stream,
                ssrc,
                err,
                msg,
            })
        }
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogMessage {
    pub level: i32,
    pub file: String,
    pub line: i32,
    pub function: String,
    pub message: String,
}

extern "C" fn on_mk_log(
    level: ::std::os::raw::c_int,
    file: *const ::std::os::raw::c_char,
    line: ::std::os::raw::c_int,
    function: *const ::std::os::raw::c_char,
    message: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_log
            .clone();
        if let Some(cb) = cb {
            let (file, function, message) = unsafe {
                (
                    const_ptr_to_string!(file),
                    const_ptr_to_string!(function),
                    const_ptr_to_string!(message),
                )
            };

            cb(LogMessage {
                level,
                file,
                line,
                function,
                message,
            })
        }
    });
}

pub struct FlowReportMessage<'a> {
    pub url_info: MediaInfo<'a>,
    pub total_bytes: usize,
    pub total_seconds: usize,
    pub is_player: bool,
    pub sender: SockInfo<'a>,
}

extern "C" fn on_mk_flow_report(
    url_info: mk_media_info,
    total_bytes: usize,
    total_seconds: usize,
    is_player: ::std::os::raw::c_int,
    sender: mk_sock_info,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_flow_report
            .clone();
        if let Some(cb) = cb {
            cb(FlowReportMessage {
                url_info: unsafe { MediaInfo::from_raw(url_info) },
                total_bytes,
                total_seconds,
                is_player: is_player != 0,
                sender: unsafe { SockInfo::from_raw(sender) },
            })
        }
    });
}

pub struct ShellLoginMessage<'a> {
    pub user_name: String,
    pub passwd: String,
    pub invoker: AuthInvoker<'a>,
    pub sender: SockInfo<'a>,
}

extern "C" fn on_mk_shell_login(
    user_name: *const ::std::os::raw::c_char,
    passwd: *const ::std::os::raw::c_char,
    invoker: mk_auth_invoker,
    sender: mk_sock_info,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_shell_login
            .clone();
        if let Some(cb) = cb {
            let (u, p) = unsafe {
                (
                    const_ptr_to_string!(user_name),
                    const_ptr_to_string!(passwd),
                )
            };
            cb(ShellLoginMessage {
                user_name: u,
                passwd: p,
                invoker: unsafe { AuthInvoker::from_raw(invoker) },
                sender: unsafe { SockInfo::from_raw(sender) },
            })
        }
    });
}

pub struct RecordTsMessage<'a> {
    pub ts: RecordInfo<'a>,
}

extern "C" fn on_mk_record_ts(ts: mk_record_info) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_record_ts
            .clone();
        if let Some(cb) = cb {
            cb(RecordTsMessage {
                ts: unsafe { RecordInfo::from_raw(ts) },
            })
        }
    });
}

pub struct RecordMp4Message<'a> {
    pub mp4: RecordInfo<'a>,
}

extern "C" fn on_mk_record_mp4(mp4: mk_record_info) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_record_mp4
            .clone();
        if let Some(cb) = cb {
            cb(RecordMp4Message {
                mp4: unsafe { RecordInfo::from_raw(mp4) },
            })
        }
    });
}

extern "C" fn on_mk_rtsp_auth(
    url_info: mk_media_info,
    realm: *const ::std::os::raw::c_char,
    user_name: *const ::std::os::raw::c_char,
    must_no_encrypt: ::std::os::raw::c_int,
    invoker: mk_rtsp_auth_invoker,
    sender: mk_sock_info,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_rtsp_auth
            .clone();
        if let Some(cb) = cb {
            let (realm, user_name) =
                unsafe { (const_ptr_to_string!(realm), const_ptr_to_string!(user_name)) };

            cb(RtspAuthMessage {
                url_info: unsafe { MediaInfo::from_raw(url_info) },
                realm,
                user_name,
                must_no_encrypt: must_no_encrypt != 0,
                invoker: unsafe { RtspAuthInvoker::from_raw(invoker) },
                sender: unsafe { SockInfo::from_raw(sender) },
            })
        }
    });
}

pub struct RtspAuthMessage<'a> {
    pub url_info: MediaInfo<'a>,
    pub realm: String,
    pub user_name: String,
    pub must_no_encrypt: bool,
    pub invoker: RtspAuthInvoker<'a>,
    pub sender: SockInfo<'a>,
}

extern "C" fn on_mk_rtsp_get_realm(
    url_info: mk_media_info,
    invoker: mk_rtsp_get_realm_invoker,
    sender: mk_sock_info,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_rtsp_get_realm
            .clone();
        if let Some(cb) = cb {
            cb(RtspGetRealmMessage {
                url_info: unsafe { MediaInfo::from_raw(url_info) },
                sender: unsafe { SockInfo::from_raw(sender) },
                invoker: unsafe { RtspGetRealmInvoker::from_raw(invoker) },
            })
        }
    });
}

pub struct RtspGetRealmMessage<'a> {
    pub url_info: MediaInfo<'a>,
    pub sender: SockInfo<'a>,
    pub invoker: RtspGetRealmInvoker<'a>,
}

pub struct RtspAuthInvoker<'a>(mk_rtsp_auth_invoker, bool, PhantomData<&'a ()>);

impl<'a> RtspAuthInvoker<'a> {
    pub(crate) unsafe fn from_raw(invoker: mk_rtsp_auth_invoker) -> Self {
        Self(invoker, false, PhantomData)
    }

    pub fn new(invoker: mk_rtsp_auth_invoker) -> Self {
        Self(invoker, false, PhantomData)
    }

    pub fn call(&self, pwd_or_md5: &str, encrypted: bool) {
        let pwd_or_md5 = const_str_to_ptr!(pwd_or_md5);
        unsafe { mk_rtsp_auth_invoker_do(self.0, encrypted as i32, pwd_or_md5.as_ptr()) }
    }

    pub fn to_owned(&self) -> OwnedRtspAuthInvoker {
        OwnedRtspAuthInvoker {
            inner: unsafe { mk_rtsp_auth_invoker_clone(self.0) },
            responded: false,
        }
    }
}

impl Clone for RtspAuthInvoker<'_> {
    fn clone(&self) -> Self {
        RtspAuthInvoker(
            unsafe { mk_rtsp_auth_invoker_clone(self.0) },
            true,
            PhantomData,
        )
    }
}

impl Drop for RtspAuthInvoker<'_> {
    fn drop(&mut self) {
        if self.1 {
            unsafe { mk_rtsp_auth_invoker_clone_release(self.0) }
        }
    }
}

/// Owned, [`Send`] handle to an [`RtspAuthInvoker`].
#[derive(Debug)]
pub struct OwnedRtspAuthInvoker {
    inner: mk_rtsp_auth_invoker,
    responded: bool,
}

impl OwnedRtspAuthInvoker {
    pub fn reply(mut self, pwd_or_md5: &str, encrypted: bool) {
        if !self.inner.is_null() {
            let pwd_or_md5 = const_str_to_ptr!(pwd_or_md5);
            unsafe { mk_rtsp_auth_invoker_do(self.inner, encrypted as i32, pwd_or_md5.as_ptr()) }
        }
        self.responded = true;
    }
}

impl Drop for OwnedRtspAuthInvoker {
    fn drop(&mut self) {
        if !self.inner.is_null() {
            unsafe {
                if !self.responded {
                    mk_rtsp_auth_invoker_do(self.inner, 0, c"".as_ptr());
                }
                mk_rtsp_auth_invoker_clone_release(self.inner);
            }
        }
    }
}

unsafe impl Send for OwnedRtspAuthInvoker {}

#[derive(Debug)]
pub struct RtspGetRealmInvoker<'a>(mk_rtsp_get_realm_invoker, bool, PhantomData<&'a ()>);

impl<'a> RtspGetRealmInvoker<'a> {
    pub(crate) unsafe fn from_raw(value: mk_rtsp_get_realm_invoker) -> Self {
        Self(value, false, PhantomData)
    }

    pub fn new(invoker: mk_rtsp_get_realm_invoker) -> Self {
        Self(invoker, false, PhantomData)
    }

    pub fn call(&self, realm: &str) {
        let realm = const_str_to_ptr!(realm);
        unsafe { mk_rtsp_get_realm_invoker_do(self.0, realm.as_ptr()) }
    }

    pub fn to_owned(&self) -> OwnedRtspGetRealmInvoker {
        OwnedRtspGetRealmInvoker {
            inner: unsafe { mk_rtsp_get_realm_invoker_clone(self.0) },
            responded: false,
        }
    }
}

impl Clone for RtspGetRealmInvoker<'_> {
    fn clone(&self) -> Self {
        RtspGetRealmInvoker(
            unsafe { mk_rtsp_get_realm_invoker_clone(self.0) },
            true,
            PhantomData,
        )
    }
}

impl Drop for RtspGetRealmInvoker<'_> {
    fn drop(&mut self) {
        if self.1 {
            unsafe { mk_rtsp_get_realm_invoker_clone_release(self.0) }
        }
    }
}

/// Owned, [`Send`] handle to an [`RtspGetRealmInvoker`].
#[derive(Debug)]
pub struct OwnedRtspGetRealmInvoker {
    inner: mk_rtsp_get_realm_invoker,
    responded: bool,
}

impl OwnedRtspGetRealmInvoker {
    pub fn reply(mut self, realm: &str) {
        if !self.inner.is_null() {
            let realm = const_str_to_ptr!(realm);
            unsafe { mk_rtsp_get_realm_invoker_do(self.inner, realm.as_ptr()) }
        }
        self.responded = true;
    }
}

impl Drop for OwnedRtspGetRealmInvoker {
    fn drop(&mut self) {
        if !self.inner.is_null() {
            unsafe {
                if !self.responded {
                    mk_rtsp_get_realm_invoker_do(self.inner, c"".as_ptr());
                }
                mk_rtsp_get_realm_invoker_clone_release(self.inner);
            }
        }
    }
}

unsafe impl Send for OwnedRtspGetRealmInvoker {}

extern "C" fn on_mk_http_before_access(
    parser: mk_parser,
    path: *mut ::std::os::raw::c_char,
    sender: mk_sock_info,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_http_before_access
            .clone();
        if let Some(cb) = cb {
            let old_path = unsafe { const_ptr_to_string!(path) };
            // ZLMediaKit expects the redirect path to be written *in place* into the
            // existing `path` buffer (per `mk_events.h`: overwriting `path` redirects).
            // The buffer capacity is unknown, but it held `old_path` + NUL, so we
            // cap the write at that length to avoid overflow (longer paths truncate).
            let cap = old_path.len();
            let new_path = cb(HttpBeforeRequestMessage {
                sender: unsafe { SockInfo::from_raw(sender) },
                parser: unsafe { Parser::from_raw(parser) },
                path: old_path,
            });

            if let Ok(c) = CString::new(new_path) {
                let bytes = c.as_bytes_with_nul();
                let n = bytes.len().min(cap + 1);
                if n > 0 {
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            bytes.as_ptr() as *const ::std::os::raw::c_char,
                            path,
                            n,
                        );
                        *path.add(n - 1) = 0; // guarantee NUL termination on truncation
                    }
                }
            }
        }
    });
}

pub struct HttpBeforeRequestMessage<'a> {
    pub sender: SockInfo<'a>,
    pub parser: Parser<'a>,
    pub path: String,
}

extern "C" fn on_mk_http_request(
    parser: mk_parser,
    invoker: mk_http_response_invoker,
    consumed: *mut ::std::os::raw::c_int,
    sender: mk_sock_info,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_http_request
            .clone();
        if let Some(cb) = cb {
            let res = cb(HttpRequestMessage {
                sender: unsafe { SockInfo::from_raw(sender) },
                parser: unsafe { Parser::from_raw(parser) },
                invoker: unsafe { HttpResponseInvoker::from_raw(invoker) },
            });
            unsafe { *consumed = res as i32 };
        }
    });
}

#[derive(Debug)]
pub struct HttpRequestMessage<'a> {
    pub sender: SockInfo<'a>,
    pub parser: Parser<'a>,
    pub invoker: HttpResponseInvoker<'a>,
}

/// `on_http_access` event message: sent when the HTTP file server receives a file
/// or directory access request; use `invoker.allow`/`deny` to control access.
#[derive(Debug)]
pub struct HttpAccessMessage<'a> {
    pub sender: SockInfo<'a>,
    pub parser: Parser<'a>,
    /// Absolute path of the requested file or directory.
    pub path: String,
    /// Whether `path` is a directory.
    pub is_dir: bool,
    pub invoker: HttpAccessPathInvoker<'a>,
}

extern "C" fn on_mk_http_access(
    parser: mk_parser,
    path: *const ::std::os::raw::c_char,
    is_dir: ::std::os::raw::c_int,
    invoker: mk_http_access_path_invoker,
    sender: mk_sock_info,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_http_access
            .clone();
        if let Some(cb) = cb {
            cb(HttpAccessMessage {
                sender: unsafe { SockInfo::from_raw(sender) },
                parser: unsafe { Parser::from_raw(parser) },
                path: unsafe { const_ptr_to_string!(path) },
                is_dir: is_dir != 0,
                invoker: unsafe { HttpAccessPathInvoker::from_raw(invoker) },
            });
        }
    });
}

fn build_c_header_ptrs(headers: &[String]) -> (Vec<CString>, Vec<*const ::std::os::raw::c_char>) {
    let cstrs: Vec<CString> = headers.iter().map(|arg| const_str_to_ptr!(arg)).collect();
    let mut ptrs: Vec<*const ::std::os::raw::c_char> = cstrs.iter().map(|s| s.as_ptr()).collect();
    ptrs.push(ptr::null());
    (cstrs, ptrs)
}

fn build_c_header_pair_ptrs(
    headers: &[(&str, &str)],
) -> (Vec<CString>, Vec<*const ::std::os::raw::c_char>) {
    let mut cstrs = Vec::with_capacity(headers.len() * 2);
    for (k, v) in headers {
        cstrs.push(const_str_to_ptr!(*k));
        cstrs.push(const_str_to_ptr!(*v));
    }
    let mut ptrs: Vec<*const ::std::os::raw::c_char> = cstrs.iter().map(|s| s.as_ptr()).collect();
    ptrs.push(ptr::null());
    (cstrs, ptrs)
}

#[derive(Debug)]
pub struct HttpResponseInvoker<'a>(mk_http_response_invoker, bool, PhantomData<&'a ()>);

impl<'a> HttpResponseInvoker<'a> {
    pub(crate) unsafe fn from_raw(invoker: mk_http_response_invoker) -> Self {
        Self(invoker, false, PhantomData)
    }

    pub fn invoke(&self, code: i32, headers: Vec<String>, body: &str) {
        let (_cstrs, mut p_argv) = build_c_header_ptrs(&headers);
        let body = const_str_to_ptr!(body);
        unsafe {
            mk_http_response_invoker_do_string(self.0, code, p_argv.as_mut_ptr(), body.as_ptr())
        }
    }

    /// Responds with an [`HttpBody`] (string, file, or buffer). `headers` are alternating key/value pairs.
    pub fn respond(&self, code: i32, headers: Vec<String>, body: &HttpBody) {
        let (_cstrs, mut p_argv) = build_c_header_ptrs(&headers);
        unsafe { mk_http_response_invoker_do(self.0, code, p_argv.as_mut_ptr(), body.inner()) }
    }

    /// Responds directly with a local file (ZLMediaKit handles MIME type, Range requests, etc.).
    /// `headers` are alternating key/value pairs.
    pub fn respond_file(&self, request: &Parser<'_>, headers: Vec<String>, file_path: &str) {
        let (_cstrs, mut p_argv) = build_c_header_ptrs(&headers);
        let file_path = const_str_to_ptr!(file_path);
        unsafe {
            mk_http_response_invoker_do_file(
                self.0,
                request.inner(),
                p_argv.as_mut_ptr(),
                file_path.as_ptr(),
            )
        }
    }

    /// Clones this invoker onto the heap so an async task can respond after the callback returns.
    pub fn to_owned(&self) -> OwnedHttpResponseInvoker {
        OwnedHttpResponseInvoker {
            inner: unsafe { mk_http_response_invoker_clone(self.0) },
            responded: false,
        }
    }
}

impl Clone for HttpResponseInvoker<'_> {
    fn clone(&self) -> Self {
        HttpResponseInvoker(
            unsafe { mk_http_response_invoker_clone(self.0) },
            true,
            PhantomData,
        )
    }
}

impl Drop for HttpResponseInvoker<'_> {
    fn drop(&mut self) {
        if self.1 {
            unsafe {
                mk_http_response_invoker_clone_release(self.0);
            }
        }
    }
}

/// Owned, [`Send`] handle to an [`HttpResponseInvoker`] that replies `500` on drop if unresponded.
#[derive(Debug)]
pub struct OwnedHttpResponseInvoker {
    inner: mk_http_response_invoker,
    responded: bool,
}

impl OwnedHttpResponseInvoker {
    pub fn respond_string(mut self, code: i32, headers: &[(&str, &str)], body: &str) {
        if !self.inner.is_null() {
            let (_cstrs, mut p_argv) = build_c_header_pair_ptrs(headers);
            let body = const_str_to_ptr!(body);
            unsafe {
                mk_http_response_invoker_do_string(
                    self.inner,
                    code,
                    p_argv.as_mut_ptr(),
                    body.as_ptr(),
                )
            }
        }
        self.responded = true;
    }

    pub fn respond_bytes(mut self, code: i32, headers: &[(&str, &str)], body: &[u8]) {
        if !self.inner.is_null() {
            let buf = Buffer::from_slice(body);
            let http_body = HttpBody::from_buffer(&buf);
            let (_cstrs, mut p_argv) = build_c_header_pair_ptrs(headers);
            unsafe {
                mk_http_response_invoker_do(
                    self.inner,
                    code,
                    p_argv.as_mut_ptr(),
                    http_body.inner(),
                )
            }
        }
        self.responded = true;
    }

    pub fn respond_body(mut self, code: i32, headers: &[(&str, &str)], body: &HttpBody) {
        if !self.inner.is_null() {
            let (_cstrs, mut p_argv) = build_c_header_pair_ptrs(headers);
            unsafe {
                mk_http_response_invoker_do(self.inner, code, p_argv.as_mut_ptr(), body.inner())
            }
        }
        self.responded = true;
    }
}

impl Drop for OwnedHttpResponseInvoker {
    fn drop(&mut self) {
        if !self.inner.is_null() {
            unsafe {
                if !self.responded {
                    let mut p_argv = [
                        c"Content-Type".as_ptr(),
                        c"text/plain".as_ptr(),
                        ptr::null(),
                    ];
                    mk_http_response_invoker_do_string(
                        self.inner,
                        500,
                        p_argv.as_mut_ptr(),
                        c"internal handler dropped".as_ptr(),
                    );
                }
                mk_http_response_invoker_clone_release(self.inner);
            }
        }
    }
}

unsafe impl Send for OwnedHttpResponseInvoker {}

pub(crate) extern "C" fn on_mk_media_changed(
    regist: ::std::os::raw::c_int,
    sender: mk_media_source,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_media_changed
            .clone();
        if let Some(cb) = cb {
            let source = unsafe { MediaSource::from_raw(sender) };
            match regist {
                0 => cb(MediaChangedMessage::UnRegist(source)),
                1 => cb(MediaChangedMessage::Regist(source)),
                _ => {}
            };
        }
    });
}

pub enum MediaChangedMessage<'a> {
    Regist(MediaSource<'a>),
    /// Emitted from ZLMediaKit's `~MediaSource()` base destructor after the derived
    /// C++ subclass has been destroyed; only non-virtual metadata (`schema`, `vhost`,
    /// `app`, `stream`, `to_unregist_snapshot`) is safe to read here.
    UnRegist(MediaSource<'a>),
}

pub(crate) extern "C" fn on_mk_media_no_reader(sender: mk_media_source) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_media_no_reader
            .clone();
        if let Some(cb) = cb {
            cb(MediaNoReaderMessage {
                sender: unsafe { MediaSource::from_raw(sender) },
            });
        }
    });
}

#[derive(Debug)]
pub struct MediaNoReaderMessage<'a> {
    pub sender: MediaSource<'a>,
}

pub(crate) extern "C" fn on_mk_media_not_found(
    url_info: mk_media_info,
    sender: mk_sock_info,
) -> std::os::raw::c_int {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_media_not_found
            .clone();
        if let Some(cb) = cb {
            return cb(MediaNotFoundMessage {
                url_info: unsafe { MediaInfo::from_raw(url_info) },
                sock_info: unsafe { SockInfo::from_raw(sender) },
            }) as i32;
        }

        0
    })
}

#[derive(Debug)]
pub struct MediaNotFoundMessage<'a> {
    pub url_info: MediaInfo<'a>,
    pub sock_info: SockInfo<'a>,
}

pub(crate) extern "C" fn on_mk_media_play(
    url_info: mk_media_info,
    invoker: mk_auth_invoker,
    sender: mk_sock_info,
) {
    crate::ffi_guard(|| {
        let (cb, cb_invoker) = {
            let guard = EVENTS.read().unwrap_or_else(|e| e.into_inner());
            (
                guard.on_media_play.clone(),
                guard.on_media_play_with_invoker.clone(),
            )
        };
        let url_info = unsafe { MediaInfo::from_raw(url_info) };
        let sock_info = unsafe { SockInfo::from_raw(sender) };
        let invoker = unsafe { AuthInvoker::from_raw(invoker) };

        if let Some(cb_invoker) = cb_invoker {
            cb_invoker(MediaPlayAuthMessage {
                url_info,
                sender: sock_info,
                invoker,
            });
        } else if let Some(cb) = cb {
            match cb(MediaPlayMessage {
                url_info,
                sender: sock_info,
            }) {
                Ok(_) => invoker.allow(),
                Err(e) => invoker.deny(&format!("on_media_play callback error: {:?}", e)),
            }
        } else {
            invoker.allow()
        }
    });
}

#[derive(Debug)]
pub struct MediaPlayMessage<'a> {
    pub url_info: MediaInfo<'a>,
    pub sender: SockInfo<'a>,
}

#[derive(Debug)]
pub struct MediaPlayAuthMessage<'a> {
    pub url_info: MediaInfo<'a>,
    pub sender: SockInfo<'a>,
    pub invoker: AuthInvoker<'a>,
}

pub(crate) extern "C" fn on_mk_media_publish(
    url_info: mk_media_info,
    invoker: mk_publish_auth_invoker,
    sender: mk_sock_info,
) {
    crate::ffi_guard(|| {
        let cb = EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_media_publish
            .clone();
        if let Some(cb) = cb {
            cb(MediaPublishMessage {
                url_info: unsafe { MediaInfo::from_raw(url_info) },
                auth_invoker: unsafe { PublishAuthInvoker::from_raw(invoker) },
                sender_inner: unsafe { SockInfo::from_raw(sender) },
            });
        }
    });
}

pub struct MediaPublishMessage<'a> {
    pub url_info: MediaInfo<'a>,
    pub auth_invoker: PublishAuthInvoker<'a>,
    pub sender_inner: SockInfo<'a>,
}

pub struct PublishAuthInvoker<'a>(mk_publish_auth_invoker, bool, PhantomData<&'a ()>);

impl<'a> PublishAuthInvoker<'a> {
    pub(crate) unsafe fn from_raw(inner: mk_publish_auth_invoker) -> Self {
        Self(inner, false, PhantomData)
    }

    /// Responds to a publish-auth request (`enable_hls`, `enable_mp4`).
    pub fn call(&self, err_msg: &str, enable_hls: bool, enable_mp4: bool) -> anyhow::Result<()> {
        let c_err = CString::new(err_msg)?;
        unsafe {
            mk_publish_auth_invoker_do(self.0, c_err.as_ptr(), enable_hls as i32, enable_mp4 as i32)
        };
        Ok(())
    }

    pub fn allow(&self, enable_hls: bool, enable_mp4: bool) {
        unsafe {
            mk_publish_auth_invoker_do(self.0, ptr::null(), enable_hls as i32, enable_mp4 as i32)
        }
    }

    pub fn deny(&self, err_msg: &str) {
        let msg = if err_msg.is_empty() {
            "publish denied"
        } else {
            err_msg
        };
        let c_err = const_str_to_ptr!(msg);
        unsafe { mk_publish_auth_invoker_do(self.0, c_err.as_ptr(), 0, 0) }
    }

    pub fn call_with_config(&self, err_msg: &str, ini: &EnvIni) -> anyhow::Result<()> {
        let c_err = CString::new(err_msg)?;
        unsafe { mk_publish_auth_invoker_do2(self.0, c_err.as_ptr(), *ini.as_ref()) };
        Ok(())
    }

    pub fn to_owned(&self) -> OwnedPublishAuthInvoker {
        OwnedPublishAuthInvoker {
            inner: unsafe { mk_publish_auth_invoker_clone(self.0) },
            responded: false,
        }
    }
}

impl Clone for PublishAuthInvoker<'_> {
    fn clone(&self) -> Self {
        PublishAuthInvoker(
            unsafe { mk_publish_auth_invoker_clone(self.0) },
            true,
            PhantomData,
        )
    }
}

impl Drop for PublishAuthInvoker<'_> {
    fn drop(&mut self) {
        unsafe {
            if self.1 {
                mk_publish_auth_invoker_clone_release(self.0);
            }
        }
    }
}

/// Owned, [`Send`] handle to a [`PublishAuthInvoker`] that denies on drop if unresponded.
#[derive(Debug)]
pub struct OwnedPublishAuthInvoker {
    inner: mk_publish_auth_invoker,
    responded: bool,
}

impl OwnedPublishAuthInvoker {
    pub fn allow(mut self, enable_hls: bool, enable_mp4: bool) {
        if !self.inner.is_null() {
            unsafe {
                mk_publish_auth_invoker_do(
                    self.inner,
                    ptr::null(),
                    enable_hls as i32,
                    enable_mp4 as i32,
                )
            }
        }
        self.responded = true;
    }

    pub fn allow_with_ini(mut self, ini: &EnvIni) {
        if !self.inner.is_null() {
            unsafe { mk_publish_auth_invoker_do2(self.inner, ptr::null(), *ini.as_ref()) }
        }
        self.responded = true;
    }

    pub fn deny(mut self, err_msg: &str) {
        if !self.inner.is_null() {
            let msg = if err_msg.is_empty() {
                "publish denied"
            } else {
                err_msg
            };
            let c_err = const_str_to_ptr!(msg);
            unsafe { mk_publish_auth_invoker_do(self.inner, c_err.as_ptr(), 0, 0) }
        }
        self.responded = true;
    }
}

impl Drop for OwnedPublishAuthInvoker {
    fn drop(&mut self) {
        if !self.inner.is_null() {
            unsafe {
                if !self.responded {
                    mk_publish_auth_invoker_do(
                        self.inner,
                        c"publish auth handler dropped".as_ptr(),
                        0,
                        0,
                    );
                }
                mk_publish_auth_invoker_clone_release(self.inner);
            }
        }
    }
}

unsafe impl Send for OwnedPublishAuthInvoker {}
