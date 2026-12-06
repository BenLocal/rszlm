//! Custom TCP/TLS/WebSocket server and client bindings (`mk_tcp.h`).

use std::{
    any::Any,
    collections::HashMap,
    os::raw::{c_char, c_int},
    sync::{Arc, RwLock},
};

use once_cell::sync::Lazy;
use rszlm_sys::*;

use crate::{
    box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr,
    obj::{Buffer, SockInfo},
    thread::EventThread,
};

/// Transport type for custom TCP servers and clients (`mk_tcp_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpType {
    Tcp,
    Ssl,
    Ws,
    Wss,
}

impl From<TcpType> for mk_tcp_type {
    fn from(t: TcpType) -> Self {
        match t {
            TcpType::Tcp => mk_tcp_type_mk_type_tcp,
            TcpType::Ssl => mk_tcp_type_mk_type_ssl,
            TcpType::Ws => mk_tcp_type_mk_type_ws,
            TcpType::Wss => mk_tcp_type_mk_type_wss,
        }
    }
}

type AnyUserData = Box<dyn Any + Send + Sync>;

crate::free_boxed_cb!(free_any_user_data, AnyUserData);

/// Non-owning handle to a ZLMediaKit server-side TCP session (`mk_tcp_session`).
#[derive(Debug, Clone, Copy)]
pub struct TcpSession(mk_tcp_session);

impl TcpSession {
    /// Returns socket address information for this session.
    pub fn sock_info(&self) -> SockInfo {
        unsafe { SockInfo::from(mk_tcp_session_get_sock_info(self.0)) }
    }

    /// Returns the event thread that owns this session.
    pub fn thread(&self) -> EventThread<'_> {
        unsafe { EventThread::from_raw(mk_thread_from_tcp_session(self.0)) }
    }

    /// Shuts down the session with an error code and message.
    pub fn shutdown(&self, err: i32, err_msg: &str) {
        let err_msg = const_str_to_ptr!(err_msg);
        unsafe { mk_tcp_session_shutdown(self.0, err, err_msg.as_ptr()) }
    }

    /// Sends raw bytes directly from the session's own network thread.
    ///
    /// For cross-thread sends, use [`send_safe`](TcpSession::send_safe).
    pub fn send(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        unsafe { mk_tcp_session_send(self.0, data.as_ptr() as *const c_char, data.len()) }
    }

    /// Sends a [`Buffer`] directly from the session's own network thread.
    pub fn send_buffer(&self, buffer: &Buffer) {
        unsafe { mk_tcp_session_send_buffer(self.0, buffer.inner()) }
    }

    /// Thread-safe send: switches to the session's event thread before sending.
    pub fn send_safe(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        unsafe { mk_tcp_session_send_safe(self.0, data.as_ptr() as *const c_char, data.len()) }
    }

    /// Thread-safe [`Buffer`] send: switches to the session's event thread before sending.
    pub fn send_buffer_safe(&self, buffer: &Buffer) {
        unsafe { mk_tcp_session_send_buffer_safe(self.0, buffer.inner()) }
    }

    /// Acquires a strong reference keeping this session alive across async boundaries.
    ///
    /// Note: do not call inside `on_create`, as ZLMediaKit invokes `on_create` from the
    /// session constructor before `shared_from_this` is initialized (call from `on_data` or `on_manager`).
    pub fn to_ref(&self) -> TcpSessionRef {
        TcpSessionRef(unsafe { mk_tcp_session_ref_from(self.0) })
    }

    /// Attaches typed user data to this session (only valid for `tcp_server_start` sessions).
    pub fn set_user_data<T: Send + Sync + 'static>(&self, data: T) {
        let boxed: AnyUserData = Box::new(data);
        unsafe {
            mk_tcp_session_set_user_data2(
                self.0,
                box_to_mut_void_ptr!(boxed),
                Some(free_any_user_data),
            );
        }
    }

    /// Reads previously attached user data of type `T` if present and matching.
    pub fn with_user_data<T: 'static, R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        let ptr = unsafe { mk_tcp_session_get_user_data(self.0) };
        if ptr.is_null() {
            return None;
        }
        let any_ref: &AnyUserData = unsafe { &*(ptr as *const AnyUserData) };
        any_ref.downcast_ref::<T>().map(f)
    }
}

unsafe impl Send for TcpSession {}
unsafe impl Sync for TcpSession {}

/// Strong reference to a [`TcpSession`] (`mk_tcp_session_ref`).
pub struct TcpSessionRef(mk_tcp_session_ref);

impl TcpSessionRef {
    /// Returns the underlying [`TcpSession`] kept alive by this reference.
    pub fn session(&self) -> TcpSession {
        TcpSession(unsafe { mk_tcp_session_from_ref(self.0) })
    }
}

impl Drop for TcpSessionRef {
    fn drop(&mut self) {
        unsafe { mk_tcp_session_ref_release(self.0) }
    }
}

unsafe impl Send for TcpSessionRef {}
unsafe impl Sync for TcpSessionRef {}

/// Starts a custom TCP/SSL/WebSocket server on `port` (`0` = random).
///
/// Returns the bound port, or `0` on failure.
pub fn tcp_server_start(port: u16, tcp_type: TcpType) -> u16 {
    unsafe { mk_tcp_server_start(port, tcp_type.into()) }
}

/// Global hub for custom TCP server session callbacks (`mk_tcp_server_events_listen`).
pub static TCP_SERVER_EVENTS: Lazy<RwLock<TcpServerEvents>> =
    Lazy::new(|| RwLock::new(TcpServerEvents::default()));

type TcpServerDataCb = Arc<dyn Fn(u16, TcpSession, Buffer) + Send + Sync>;
type TcpServerDisconnectCb = Arc<dyn Fn(u16, TcpSession, i32, String) + Send + Sync>;

/// Callback registry for custom TCP servers started via [`tcp_server_start`].
#[derive(Default)]
pub struct TcpServerEvents {
    inner: mk_tcp_session_events,
    on_create: Option<Arc<dyn Fn(u16, TcpSession) + Send + Sync>>,
    on_data: Option<TcpServerDataCb>,
    on_manager: Option<Arc<dyn Fn(u16, TcpSession) + Send + Sync>>,
    on_disconnect: Option<TcpServerDisconnectCb>,
}

impl TcpServerEvents {
    fn subscribe(&self) {
        unsafe { mk_tcp_server_events_listen(&self.inner as *const mk_tcp_session_events) }
    }

    pub fn on_create(&mut self, cb: impl Fn(u16, TcpSession) + Send + Sync + 'static) {
        self.on_create = Some(Arc::new(cb));
        self.inner.on_mk_tcp_session_create = Some(on_tcp_session_create);
        self.subscribe();
    }

    pub fn on_data(&mut self, cb: impl Fn(u16, TcpSession, Buffer) + Send + Sync + 'static) {
        self.on_data = Some(Arc::new(cb));
        self.inner.on_mk_tcp_session_data = Some(on_tcp_session_data);
        self.subscribe();
    }

    pub fn on_manager(&mut self, cb: impl Fn(u16, TcpSession) + Send + Sync + 'static) {
        self.on_manager = Some(Arc::new(cb));
        self.inner.on_mk_tcp_session_manager = Some(on_tcp_session_manager);
        self.subscribe();
    }

    pub fn on_disconnect(
        &mut self,
        cb: impl Fn(u16, TcpSession, i32, String) + Send + Sync + 'static,
    ) {
        self.on_disconnect = Some(Arc::new(cb));
        self.inner.on_mk_tcp_session_disconnect = Some(on_tcp_session_disconnect);
        self.subscribe();
    }
}

extern "C" fn on_tcp_session_create(server_port: u16, session: mk_tcp_session) {
    crate::ffi_guard(|| {
        let cb = TCP_SERVER_EVENTS.read().unwrap().on_create.clone();
        if let Some(cb) = cb {
            cb(server_port, TcpSession(session));
        }
    });
}

extern "C" fn on_tcp_session_data(server_port: u16, session: mk_tcp_session, buffer: mk_buffer) {
    crate::ffi_guard(|| {
        let cb = TCP_SERVER_EVENTS.read().unwrap().on_data.clone();
        if let Some(cb) = cb {
            // ZLMediaKit passes a stack-allocated shared_ptr address; retain a reference.
            let buf = unsafe { Buffer::from_raw_ref(buffer) };
            cb(server_port, TcpSession(session), buf);
        }
    });
}

extern "C" fn on_tcp_session_manager(server_port: u16, session: mk_tcp_session) {
    crate::ffi_guard(|| {
        let cb = TCP_SERVER_EVENTS.read().unwrap().on_manager.clone();
        if let Some(cb) = cb {
            cb(server_port, TcpSession(session));
        }
    });
}

extern "C" fn on_tcp_session_disconnect(
    server_port: u16,
    session: mk_tcp_session,
    code: c_int,
    msg: *const c_char,
) {
    crate::ffi_guard(|| {
        let cb = TCP_SERVER_EVENTS.read().unwrap().on_disconnect.clone();
        if let Some(cb) = cb {
            let msg = unsafe { const_ptr_to_string!(msg) };
            cb(server_port, TcpSession(session), code, msg);
        }
    });
}

/// Non-owning handle to a [`TcpClient`] passed into client callbacks.
#[derive(Debug, Clone, Copy)]
pub struct TcpClientHandle(mk_tcp_client);

impl TcpClientHandle {
    /// Returns socket address information for this client.
    pub fn sock_info(&self) -> SockInfo {
        unsafe { SockInfo::from(mk_tcp_client_get_sock_info(self.0)) }
    }

    /// Returns the event thread that owns this client.
    pub fn thread(&self) -> EventThread<'_> {
        unsafe { EventThread::from_raw(mk_thread_from_tcp_client(self.0)) }
    }

    /// Initiates an asynchronous connection to `host:port` with `timeout_sec`.
    pub fn connect(&self, host: &str, port: u16, timeout_sec: f32) {
        let host = const_str_to_ptr!(host);
        unsafe { mk_tcp_client_connect(self.0, host.as_ptr(), port, timeout_sec) }
    }

    /// Sends raw bytes directly from the client's own network thread.
    ///
    /// For cross-thread sends, use [`send_safe`](TcpClientHandle::send_safe).
    pub fn send(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        unsafe {
            mk_tcp_client_send(self.0, data.as_ptr() as *const c_char, data.len() as c_int);
        }
    }

    /// Sends a [`Buffer`] directly from the client's own network thread.
    pub fn send_buffer(&self, buffer: &Buffer) {
        unsafe { mk_tcp_client_send_buffer(self.0, buffer.inner()) }
    }

    /// Thread-safe send: switches to the client's event thread before sending.
    pub fn send_safe(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        unsafe {
            mk_tcp_client_send_safe(self.0, data.as_ptr() as *const c_char, data.len() as c_int);
        }
    }

    /// Thread-safe [`Buffer`] send: switches to the client's event thread before sending.
    pub fn send_buffer_safe(&self, buffer: &Buffer) {
        unsafe { mk_tcp_client_send_buffer_safe(self.0, buffer.inner()) }
    }

    /// Attaches typed user data to this client.
    pub fn set_user_data<T: Send + Sync + 'static>(&self, data: T) {
        let boxed: AnyUserData = Box::new(data);
        unsafe {
            mk_tcp_client_set_user_data2(
                self.0,
                box_to_mut_void_ptr!(boxed),
                Some(free_any_user_data),
            );
        }
    }

    /// Reads previously attached user data of type `T` if present and matching.
    pub fn with_user_data<T: 'static, R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        let ptr = unsafe { mk_tcp_client_get_user_data(self.0) };
        if ptr.is_null() {
            return None;
        }
        let any_ref: &AnyUserData = unsafe { &*(ptr as *const AnyUserData) };
        any_ref.downcast_ref::<T>().map(f)
    }
}

unsafe impl Send for TcpClientHandle {}
unsafe impl Sync for TcpClientHandle {}

type TcpClientStatusCb = Arc<dyn Fn(TcpClientHandle, i32, String) + Send + Sync>;

#[derive(Default)]
struct TcpClientCallbacks {
    on_connect: Option<TcpClientStatusCb>,
    on_disconnect: Option<TcpClientStatusCb>,
    on_data: Option<Arc<dyn Fn(TcpClientHandle, Buffer) + Send + Sync>>,
    on_manager: Option<Arc<dyn Fn(TcpClientHandle) + Send + Sync>>,
}

static TCP_CLIENT_CALLBACKS: Lazy<RwLock<HashMap<usize, Arc<TcpClientCallbacks>>>> =
    Lazy::new(|| RwLock::new(HashMap::new()));

extern "C" fn on_tcp_client_connect(client: mk_tcp_client, code: c_int, msg: *const c_char) {
    crate::ffi_guard(|| {
        let cb = TCP_CLIENT_CALLBACKS
            .read()
            .unwrap()
            .get(&(client as usize))
            .and_then(|c| c.on_connect.clone());
        if let Some(cb) = cb {
            let msg = unsafe { const_ptr_to_string!(msg) };
            cb(TcpClientHandle(client), code, msg);
        }
    });
}

extern "C" fn on_tcp_client_disconnect(client: mk_tcp_client, code: c_int, msg: *const c_char) {
    crate::ffi_guard(|| {
        let cb = TCP_CLIENT_CALLBACKS
            .read()
            .unwrap()
            .get(&(client as usize))
            .and_then(|c| c.on_disconnect.clone());
        if let Some(cb) = cb {
            let msg = unsafe { const_ptr_to_string!(msg) };
            cb(TcpClientHandle(client), code, msg);
        }
    });
}

extern "C" fn on_tcp_client_data(client: mk_tcp_client, buffer: mk_buffer) {
    crate::ffi_guard(|| {
        let cb = TCP_CLIENT_CALLBACKS
            .read()
            .unwrap()
            .get(&(client as usize))
            .and_then(|c| c.on_data.clone());
        if let Some(cb) = cb {
            // ZLMediaKit passes a stack-allocated shared_ptr address; retain a reference.
            let buf = unsafe { Buffer::from_raw_ref(buffer) };
            cb(TcpClientHandle(client), buf);
        }
    });
}

extern "C" fn on_tcp_client_manager(client: mk_tcp_client) {
    crate::ffi_guard(|| {
        let cb = TCP_CLIENT_CALLBACKS
            .read()
            .unwrap()
            .get(&(client as usize))
            .and_then(|c| c.on_manager.clone());
        if let Some(cb) = cb {
            cb(TcpClientHandle(client));
        }
    });
}

/// Builder for [`TcpClient`].
#[derive(Default)]
pub struct TcpClientBuilder {
    tcp_type: Option<TcpType>,
    callbacks: TcpClientCallbacks,
}

impl TcpClientBuilder {
    pub fn new(tcp_type: TcpType) -> Self {
        Self {
            tcp_type: Some(tcp_type),
            callbacks: TcpClientCallbacks::default(),
        }
    }

    pub fn on_connect(
        mut self,
        cb: impl Fn(TcpClientHandle, i32, String) + Send + Sync + 'static,
    ) -> Self {
        self.callbacks.on_connect = Some(Arc::new(cb));
        self
    }

    pub fn on_disconnect(
        mut self,
        cb: impl Fn(TcpClientHandle, i32, String) + Send + Sync + 'static,
    ) -> Self {
        self.callbacks.on_disconnect = Some(Arc::new(cb));
        self
    }

    pub fn on_data(mut self, cb: impl Fn(TcpClientHandle, Buffer) + Send + Sync + 'static) -> Self {
        self.callbacks.on_data = Some(Arc::new(cb));
        self
    }

    pub fn on_manager(mut self, cb: impl Fn(TcpClientHandle) + Send + Sync + 'static) -> Self {
        self.callbacks.on_manager = Some(Arc::new(cb));
        self
    }

    pub fn build(self) -> TcpClient {
        let mut events = mk_tcp_client_events {
            on_mk_tcp_client_connect: self
                .callbacks
                .on_connect
                .as_ref()
                .map(|_| on_tcp_client_connect as _),
            on_mk_tcp_client_disconnect: self
                .callbacks
                .on_disconnect
                .as_ref()
                .map(|_| on_tcp_client_disconnect as _),
            on_mk_tcp_client_data: self
                .callbacks
                .on_data
                .as_ref()
                .map(|_| on_tcp_client_data as _),
            on_mk_tcp_client_manager: self
                .callbacks
                .on_manager
                .as_ref()
                .map(|_| on_tcp_client_manager as _),
        };
        let tcp_type = self.tcp_type.unwrap_or(TcpType::Tcp);
        let client = unsafe { mk_tcp_client_create(&mut events, tcp_type.into()) };
        TCP_CLIENT_CALLBACKS
            .write()
            .unwrap()
            .insert(client as usize, Arc::new(self.callbacks));
        TcpClient(client)
    }
}

/// Owned custom TCP/SSL/WebSocket client (`mk_tcp_client`).
pub struct TcpClient(mk_tcp_client);

impl TcpClient {
    /// Returns a non-owning handle to this client.
    pub fn handle(&self) -> TcpClientHandle {
        TcpClientHandle(self.0)
    }

    /// Returns socket address information for this client.
    pub fn sock_info(&self) -> SockInfo {
        self.handle().sock_info()
    }

    /// Returns the event thread that owns this client.
    pub fn thread(&self) -> EventThread<'_> {
        unsafe { EventThread::from_raw(mk_thread_from_tcp_client(self.0)) }
    }

    /// Initiates an asynchronous connection to `host:port` with `timeout_sec`.
    pub fn connect(&self, host: &str, port: u16, timeout_sec: f32) {
        self.handle().connect(host, port, timeout_sec);
    }

    /// Sends raw bytes directly from the client's own network thread.
    pub fn send(&self, data: &[u8]) {
        self.handle().send(data);
    }

    /// Sends a [`Buffer`] directly from the client's own network thread.
    pub fn send_buffer(&self, buffer: &Buffer) {
        self.handle().send_buffer(buffer);
    }

    /// Thread-safe send: switches to the client's event thread before sending.
    pub fn send_safe(&self, data: &[u8]) {
        self.handle().send_safe(data);
    }

    /// Thread-safe [`Buffer`] send: switches to the client's event thread before sending.
    pub fn send_buffer_safe(&self, buffer: &Buffer) {
        self.handle().send_buffer_safe(buffer);
    }

    /// Attaches typed user data to this client.
    pub fn set_user_data<T: Send + Sync + 'static>(&self, data: T) {
        self.handle().set_user_data(data);
    }

    /// Reads previously attached user data of type `T` if present and matching.
    pub fn with_user_data<T: 'static, R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        self.handle().with_user_data(f)
    }
}

impl Drop for TcpClient {
    fn drop(&mut self) {
        unsafe { mk_tcp_client_release(self.0) }
        TCP_CLIENT_CALLBACKS
            .write()
            .unwrap()
            .remove(&(self.0 as usize));
    }
}

unsafe impl Send for TcpClient {}
unsafe impl Sync for TcpClient {}
