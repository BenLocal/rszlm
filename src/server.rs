use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr};

pub fn http_server_start(port: u16, ssl: bool) {
    unsafe {
        mk_http_server_start(port, ssl as i32);
    }
}

pub fn rtsp_server_start(port: u16, ssl: bool) {
    unsafe {
        mk_rtsp_server_start(port, ssl as i32);
    }
}

pub fn rtmp_server_start(port: u16, ssl: bool) {
    unsafe {
        mk_rtmp_server_start(port, ssl as i32);
    }
}

pub fn rtp_server_start(port: u16) {
    unsafe {
        mk_rtp_server_start(port);
    }
}

pub fn srt_server_start(port: u16) {
    unsafe {
        mk_srt_server_start(port);
    }
}

pub fn stop_all_server() {
    unsafe {
        mk_stop_all_server();
    }
}

/// RTP 服务器 TCP 模式（UDP 收流始终开启；本枚举只控制 TCP 行为）。
///
/// 对应 mk_rtp_server.h `tcp_mode`：0 不监听端口 / 1 监听端口 / 2 主动连接到服务端。
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RtpServerTcpMode {
    /// 纯 UDP，不开 TCP。
    #[default]
    Disabled = 0,
    /// TCP 被动：监听端口等对端连入（GB28181 常用）。
    Passive = 1,
    /// TCP 主动：随后用 [`RtpServer::connect`] 主动连到对端。
    Active = 2,
}

/// [`RtpServer`] 的完整构造器，统一走 `mk_rtp_server_create3`。
///
/// `RtpServer::new` 只覆盖 port/tcp_mode/stream_id；需要定制 vhost/app 或开启
/// GB28181 单端口多路复用（multiplex）时用本 Builder。
pub struct RtpServerBuilder {
    port: u16,
    tcp_mode: RtpServerTcpMode,
    vhost: String,
    app: String,
    stream_id: String,
    multiplex: bool,
}

impl RtpServerBuilder {
    /// 默认值：port=0（随机）、tcp_mode=Disabled、vhost=DEFAULT_VHOST、app="rtp"、multiplex=false。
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

    /// GB28181 单端口多路复用（按 SSRC 区分多路流）。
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

    /// 更新本服务器的 SSRC 过滤值（多路复用/按 SSRC 认流时用）。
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

/// Frees the boxed detach callback when ZLMediaKit's shared_ptr deleter fires.
extern "C" fn free_on_detach_cb(user_data: *mut ::std::os::raw::c_void) {
    crate::ffi_guard(|| {
        if !user_data.is_null() {
            unsafe {
                let _ = Box::from_raw(user_data as *mut OnRtpServerDetachCallbackFn);
            }
        }
    });
}

extern "C" fn on_rtp_server_detach(user_data: *mut ::std::os::raw::c_void) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnRtpServerDetachCallbackFn = std::mem::transmute(user_data);
        cb();
    });
}

type OnRtpServerConnectedCallbackFn = Box<dyn FnMut(i32, String, i32) + Send + Sync + 'static>;

/// Frees the boxed connected callback when ZLMediaKit's shared_ptr deleter fires.
extern "C" fn free_on_connected_cb(user_data: *mut ::std::os::raw::c_void) {
    crate::ffi_guard(|| {
        if !user_data.is_null() {
            unsafe {
                let _ = Box::from_raw(user_data as *mut OnRtpServerConnectedCallbackFn);
            }
        }
    });
}

extern "C" fn on_rtp_server_connected(
    user_data: *mut ::std::os::raw::c_void,
    err: ::std::os::raw::c_int,
    what: *const ::std::os::raw::c_char,
    sys_err: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnRtpServerConnectedCallbackFn = std::mem::transmute(user_data);
        cb(err, const_ptr_to_string!(what), sys_err);
    });
}

impl Drop for RtpServer {
    fn drop(&mut self) {
        unsafe { mk_rtp_server_release(self.0) }
    }
}

/// RTP 收流信息（[`rtp_get_info`] 的结果）。
#[derive(Debug, Clone)]
pub struct RtpInfo {
    pub exist: bool,
    /// 注意：当前 ZLM 实现（api/source/mk_rtp_server.cpp）此参数实际传的是 local_ip（上游 quirk，如实透传）。
    pub peer_ip: String,
    pub peer_port: u16,
    pub local_ip: String,
    pub local_port: u16,
    pub identifier: String,
}

// mk_rtp_get_info 的 C 回调没有 user_data，无法携带闭包；ZLM 实现是调用栈内同步
// 回调（已核对 api/source/mk_rtp_server.cpp），故用线程本地槽接收结果。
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

/// 查询 RTP 收流信息（`DEFAULT_VHOST` 下按 app/stream 查，ZLM 侧写死）。
///
/// 流不存在时返回 `Some(RtpInfo { exist: false, .. })`（指针字段为空串）；
/// 仅当 ZLM 未同步触发回调（当前实现不会发生）才返回 `None`。
pub fn rtp_get_info(app: &str, stream: &str) -> Option<RtpInfo> {
    let app = const_str_to_ptr!(app);
    let stream = const_str_to_ptr!(stream);
    RTP_INFO_SLOT.with(|slot| *slot.borrow_mut() = None);
    unsafe { mk_rtp_get_info(app.as_ptr(), stream.as_ptr(), Some(on_rtp_get_info)) };
    RTP_INFO_SLOT.with(|slot| slot.borrow_mut().take())
}

/// 暂停 RTP 收流超时检查（如回放暂停时避免被误判超时踢流）。
pub fn rtp_pause_check(app: &str, stream: &str) {
    let app = const_str_to_ptr!(app);
    let stream = const_str_to_ptr!(stream);
    unsafe { mk_rtp_pause_check(app.as_ptr(), stream.as_ptr()) }
}

/// 恢复 RTP 收流超时检查（与 [`rtp_pause_check`] 配对）。
pub fn rtp_resume_check(app: &str, stream: &str) {
    let app = const_str_to_ptr!(app);
    let stream = const_str_to_ptr!(stream);
    unsafe { mk_rtp_resume_check(app.as_ptr(), stream.as_ptr()) }
}
