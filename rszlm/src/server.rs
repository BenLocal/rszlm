use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr};

pub fn http_server_start(port: u16, ssl: bool) -> u16 {
    unsafe { mk_http_server_start(port, ssl as i32) }
}

pub fn rtsp_server_start(port: u16, ssl: bool) -> u16 {
    unsafe { mk_rtsp_server_start(port, ssl as i32) }
}

pub fn rtmp_server_start(port: u16, ssl: bool) -> u16 {
    unsafe { mk_rtmp_server_start(port, ssl as i32) }
}

pub fn rtp_server_start(port: u16) -> u16 {
    unsafe { mk_rtp_server_start(port) }
}

pub fn srt_server_start(port: u16) -> u16 {
    unsafe { mk_srt_server_start(port) }
}

/// Starts the debug telnet shell server. Returns `0` on failure, or the bound port.
pub fn shell_server_start(port: u16) -> u16 {
    unsafe { mk_shell_server_start(port) }
}

pub fn stop_all_server() {
    unsafe {
        mk_stop_all_server();
    }
}

/// TCP behavior for an RTP server (UDP receiving is always enabled).
///
/// Maps to `tcp_mode` in `mk_rtp_server.h`: 0 disabled / 1 passive listen / 2 active connect.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RtpServerTcpMode {
    /// UDP only; TCP disabled.
    #[default]
    Disabled = 0,
    /// TCP passive: listen for incoming peer connections (common in GB28181).
    Passive = 1,
    /// TCP active: call [`RtpServer::connect`] to connect out to the peer.
    Active = 2,
}

/// Full builder for [`RtpServer`], backed by `mk_rtp_server_create3`.
///
/// `RtpServer::new` only configures `port`, `tcp_mode`, and `stream_id`; use this builder
/// to customize `vhost`/`app` or enable GB28181 single-port multiplexing (`multiplex`).
pub struct RtpServerBuilder {
    port: u16,
    tcp_mode: RtpServerTcpMode,
    vhost: String,
    app: String,
    stream_id: String,
    multiplex: bool,
}

impl RtpServerBuilder {
    /// Defaults: `port = 0` (random), `tcp_mode = Disabled`, `vhost = DEFAULT_VHOST`,
    /// `app = "rtp"`, `multiplex = false`.
    pub fn new(stream_id: &str) -> Self {
        Self {
            port: 0,
            tcp_mode: RtpServerTcpMode::Disabled,
            vhost: crate::DEFAULT_VHOST.to_string(),
            app: "rtp".to_string(),
            stream_id: stream_id.to_string(),
            multiplex: false,
        }
    }

    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub fn tcp_mode(mut self, tcp_mode: RtpServerTcpMode) -> Self {
        self.tcp_mode = tcp_mode;
        self
    }

    pub fn vhost(mut self, vhost: &str) -> Self {
        self.vhost = vhost.to_string();
        self
    }

    pub fn app(mut self, app: &str) -> Self {
        self.app = app.to_string();
        self
    }

    /// Enables GB28181 single-port multiplexing (demultiplexes multiple streams by SSRC).
    pub fn multiplex(mut self, multiplex: bool) -> Self {
        self.multiplex = multiplex;
        self
    }

    pub fn build(self) -> RtpServer {
        let vhost = const_str_to_ptr!(self.vhost);
        let app = const_str_to_ptr!(self.app);
        let stream_id = const_str_to_ptr!(self.stream_id);
        RtpServer(unsafe {
            mk_rtp_server_create3(
                self.port,
                self.tcp_mode as i32,
                vhost.as_ptr(),
                app.as_ptr(),
                stream_id.as_ptr(),
                self.multiplex as i32,
            )
        })
    }
}

pub struct RtpServer(mk_rtp_server);

impl RtpServer {
    pub fn new(port: u16, tcp_mode: RtpServerTcpMode, stream_id: &str) -> Self {
        let stream_id = const_str_to_ptr!(stream_id);
        Self(unsafe { mk_rtp_server_create(port, tcp_mode as i32, stream_id.as_ptr()) })
    }

    pub fn bind_port(&self) -> u16 {
        unsafe { mk_rtp_server_port(self.0) }
    }

    /// Updates the SSRC filter for this server (used with multiplexing or SSRC matching).
    pub fn update_ssrc(&self, ssrc: u32) {
        unsafe { mk_rtp_server_update_ssrc(self.0, ssrc) }
    }

    pub fn on_detach<T>(&self, cb: T)
    where
        T: FnMut() + Send + Sync + 'static,
    {
        self.on_detach_inner(Box::new(cb));
    }

    fn on_detach_inner(&self, cb: OnRtpServerDetachCallbackFn) {
        unsafe {
            mk_rtp_server_set_on_detach2(
                self.0,
                Some(on_rtp_server_detach),
                box_to_mut_void_ptr!(cb),
                Some(free_on_detach_cb),
            )
        }
    }

    pub fn connect<T>(&self, url: &str, dst_port: u16, cb: T)
    where
        T: FnMut(i32, String, i32) + Send + Sync + 'static,
    {
        self.connect_inner(url, dst_port, Box::new(cb));
    }

    fn connect_inner(&self, url: &str, dst_port: u16, cb: OnRtpServerConnectedCallbackFn) {
        let url = const_str_to_ptr!(url);
        unsafe {
            mk_rtp_server_connect2(
                self.0,
                url.as_ptr(),
                dst_port,
                Some(on_rtp_server_connected),
                box_to_mut_void_ptr!(cb),
                Some(free_on_connected_cb),
            )
        }
    }
}

type OnRtpServerDetachCallbackFn = Box<dyn FnMut() + Send + Sync + 'static>;

crate::free_boxed_cb!(free_on_detach_cb, OnRtpServerDetachCallbackFn);

extern "C" fn on_rtp_server_detach(user_data: *mut ::std::os::raw::c_void) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnRtpServerDetachCallbackFn =
            &mut *(user_data as *mut OnRtpServerDetachCallbackFn);
        cb();
    });
}

type OnRtpServerConnectedCallbackFn = Box<dyn FnMut(i32, String, i32) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_on_connected_cb, OnRtpServerConnectedCallbackFn);

extern "C" fn on_rtp_server_connected(
    user_data: *mut ::std::os::raw::c_void,
    err: ::std::os::raw::c_int,
    what: *const ::std::os::raw::c_char,
    sys_err: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnRtpServerConnectedCallbackFn =
            &mut *(user_data as *mut OnRtpServerConnectedCallbackFn);
        cb(err, const_ptr_to_string!(what), sys_err);
    });
}

impl Drop for RtpServer {
    fn drop(&mut self) {
        unsafe { mk_rtp_server_release(self.0) }
    }
}

unsafe impl Send for RtpServer {}
unsafe impl Sync for RtpServer {}

/// RTP ingest session info returned by [`rtp_get_info`].
#[derive(Debug, Clone)]
pub struct RtpInfo {
    pub exist: bool,
    /// Note: upstream `api/source/mk_rtp_server.cpp` currently passes `local_ip` here (forwarded verbatim).
    pub peer_ip: String,
    pub peer_port: u16,
    pub local_ip: String,
    pub local_port: u16,
    pub identifier: String,
}

// `mk_rtp_get_info` takes no `user_data` pointer, so it cannot carry a closure;
// ZLMediaKit invokes it synchronously on the calling stack, so a thread-local slot captures the result.
thread_local! {
    static RTP_INFO_SLOT: std::cell::RefCell<Option<RtpInfo>> =
        const { std::cell::RefCell::new(None) };
}

extern "C" fn on_rtp_get_info(
    exist: ::std::os::raw::c_int,
    peer_ip: *const ::std::os::raw::c_char,
    peer_port: u16,
    local_ip: *const ::std::os::raw::c_char,
    local_port: u16,
    identifier: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| {
        let info = unsafe {
            RtpInfo {
                exist: exist != 0,
                peer_ip: const_ptr_to_string!(peer_ip),
                peer_port,
                local_ip: const_ptr_to_string!(local_ip),
                local_port,
                identifier: const_ptr_to_string!(identifier),
            }
        };
        RTP_INFO_SLOT.with(|slot| *slot.borrow_mut() = Some(info));
    });
}

/// Queries RTP ingest info by `app` and `stream` under `DEFAULT_VHOST` (hardcoded in ZLMediaKit).
///
/// When the stream does not exist, returns `Some(RtpInfo { exist: false, .. })` with empty string fields;
/// returns `None` only if ZLMediaKit did not invoke the callback synchronously.
pub fn rtp_get_info(app: &str, stream: &str) -> Option<RtpInfo> {
    let app = const_str_to_ptr!(app);
    let stream = const_str_to_ptr!(stream);
    RTP_INFO_SLOT.with(|slot| *slot.borrow_mut() = None);
    unsafe { mk_rtp_get_info(app.as_ptr(), stream.as_ptr(), Some(on_rtp_get_info)) };
    RTP_INFO_SLOT.with(|slot| slot.borrow_mut().take())
}

/// Pauses RTP ingest timeout checks (e.g. during paused playback to avoid spurious timeouts).
pub fn rtp_pause_check(app: &str, stream: &str) {
    let app = const_str_to_ptr!(app);
    let stream = const_str_to_ptr!(stream);
    unsafe { mk_rtp_pause_check(app.as_ptr(), stream.as_ptr()) }
}

/// Resumes RTP ingest timeout checks (paired with [`rtp_pause_check`]).
pub fn rtp_resume_check(app: &str, stream: &str) {
    let app = const_str_to_ptr!(app);
    let stream = const_str_to_ptr!(stream);
    unsafe { mk_rtp_resume_check(app.as_ptr(), stream.as_ptr()) }
}
