//! Custom TCP/TLS/WebSocket server and client bindings (`mk_tcp.h`).

use std::{
    any::Any,
    collections::HashMap,
    marker::PhantomData,
    os::raw::{c_char, c_int},
    sync::{Arc, LazyLock, RwLock},
};

use rszlm_sys::*;

use crate::{
    const_ptr_to_string, const_str_to_ptr,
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

type AnyUserData = Arc<dyn Any + Send + Sync>;

static USER_DATA_MAP: LazyLock<RwLock<HashMap<usize, AnyUserData>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

extern "C" fn free_user_data_tombstone(user_data: *mut ::std::os::raw::c_void) {
    crate::ffi_guard(|| {
        if !user_data.is_null() {
            let key = unsafe { *Box::from_raw(user_data as *mut usize) };
            USER_DATA_MAP
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&key);
        }
    });
}

fn store_user_data<T: Send + Sync + 'static>(
    key: usize,
    data: T,
    ensure_tombstone: impl FnOnce(*mut ::std::os::raw::c_void),
) {
    let mut map = USER_DATA_MAP.write().unwrap_or_else(|e| e.into_inner());
    map.insert(key, Arc::new(data));
    ensure_tombstone(Box::into_raw(Box::new(key)) as *mut ::std::os::raw::c_void);
}

fn read_user_data<T: 'static, R>(key: usize, f: impl FnOnce(&T) -> R) -> Option<R> {
    let entry = USER_DATA_MAP
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()?;
    entry.downcast_ref::<T>().map(f)
}

/// Borrowed handle to a ZLMediaKit server-side TCP session (`mk_tcp_session`).
///
/// The lifetime `'a` binds this handle to the callback invocation or [`TcpSessionRef`].
#[derive(Debug, Clone, Copy)]
pub struct TcpSession<'a>(mk_tcp_session, PhantomData<&'a ()>);

impl<'a> TcpSession<'a> {
    /// Returns socket address information for this session.
    pub fn sock_info(&self) -> SockInfo<'a> {
        unsafe { SockInfo::from_raw(mk_tcp_session_get_sock_info(self.0)) }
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
        store_user_data(self.0 as usize, data, |tombstone| unsafe {
            if mk_tcp_session_get_user_data(self.0).is_null() {
                mk_tcp_session_set_user_data2(self.0, tombstone, Some(free_user_data_tombstone));
            } else {
                let _ = Box::from_raw(tombstone as *mut usize);
            }
        });
    }

    /// Reads previously attached user data of type `T` if present and matching.
    pub fn with_user_data<T: 'static, R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        read_user_data(self.0 as usize, f)
    }
}

/// Strong reference to a [`TcpSession`] (`mk_tcp_session_ref`).
pub struct TcpSessionRef(mk_tcp_session_ref);

impl TcpSessionRef {
    /// Returns a [`TcpSession`] view tied to the lifetime of this reference.
    pub fn session(&self) -> TcpSession<'_> {
        TcpSession(unsafe { mk_tcp_session_from_ref(self.0) }, PhantomData)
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
pub static TCP_SERVER_EVENTS: LazyLock<RwLock<TcpServerEvents>> =
    LazyLock::new(|| RwLock::new(TcpServerEvents::default()));

type TcpServerSessionCb = Arc<dyn for<'a> Fn(u16, TcpSession<'a>) + Send + Sync>;
type TcpServerDataCb = Arc<dyn for<'a> Fn(u16, TcpSession<'a>, Buffer) + Send + Sync>;
type TcpServerDisconnectCb = Arc<dyn for<'a> Fn(u16, TcpSession<'a>, i32, String) + Send + Sync>;

/// Callback registry for custom TCP servers started via [`tcp_server_start`].
#[derive(Default)]
pub struct TcpServerEvents {
    inner: mk_tcp_session_events,
    on_create: Option<TcpServerSessionCb>,
    on_data: Option<TcpServerDataCb>,
    on_manager: Option<TcpServerSessionCb>,
    on_disconnect: Option<TcpServerDisconnectCb>,
}

impl TcpServerEvents {
    fn subscribe(&self) {
        unsafe { mk_tcp_server_events_listen(&self.inner as *const mk_tcp_session_events) }
    }

    pub fn on_create(&mut self, cb: impl for<'a> Fn(u16, TcpSession<'a>) + Send + Sync + 'static) {
        self.on_create = Some(Arc::new(cb));
        self.inner.on_mk_tcp_session_create = Some(on_tcp_session_create);
        self.subscribe();
    }

    pub fn on_data(
        &mut self,
        cb: impl for<'a> Fn(u16, TcpSession<'a>, Buffer) + Send + Sync + 'static,
    ) {
        self.on_data = Some(Arc::new(cb));
        self.inner.on_mk_tcp_session_data = Some(on_tcp_session_data);
        self.subscribe();
    }

    pub fn on_manager(&mut self, cb: impl for<'a> Fn(u16, TcpSession<'a>) + Send + Sync + 'static) {
        self.on_manager = Some(Arc::new(cb));
        self.inner.on_mk_tcp_session_manager = Some(on_tcp_session_manager);
        self.subscribe();
    }

    pub fn on_disconnect(
        &mut self,
        cb: impl for<'a> Fn(u16, TcpSession<'a>, i32, String) + Send + Sync + 'static,
    ) {
        self.on_disconnect = Some(Arc::new(cb));
        self.inner.on_mk_tcp_session_disconnect = Some(on_tcp_session_disconnect);
        self.subscribe();
    }
}

extern "C" fn on_tcp_session_create(server_port: u16, session: mk_tcp_session) {
    crate::ffi_guard(|| {
        let cb = TCP_SERVER_EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_create
            .clone();
        if let Some(cb) = cb {
            cb(server_port, TcpSession(session, PhantomData));
        }
    });
}

extern "C" fn on_tcp_session_data(server_port: u16, session: mk_tcp_session, buffer: mk_buffer) {
    crate::ffi_guard(|| {
        let cb = TCP_SERVER_EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_data
            .clone();
        if let Some(cb) = cb {
            // ZLMediaKit passes a stack-allocated shared_ptr address; retain a reference.
            let buf = unsafe { Buffer::from_raw_ref(buffer) };
            cb(server_port, TcpSession(session, PhantomData), buf);
        }
    });
}

extern "C" fn on_tcp_session_manager(server_port: u16, session: mk_tcp_session) {
    crate::ffi_guard(|| {
        let cb = TCP_SERVER_EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_manager
            .clone();
        if let Some(cb) = cb {
            cb(server_port, TcpSession(session, PhantomData));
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
        let cb = TCP_SERVER_EVENTS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .on_disconnect
            .clone();
        if let Some(cb) = cb {
            let msg = unsafe { const_ptr_to_string!(msg) };
            cb(server_port, TcpSession(session, PhantomData), code, msg);
        }
    });
}

/// Borrowed handle to a [`TcpClient`] tied to the lifetime `'a` of the client or callback.
#[derive(Debug, Clone, Copy)]
pub struct TcpClientHandle<'a>(mk_tcp_client, PhantomData<&'a ()>);

impl<'a> TcpClientHandle<'a> {
    /// Returns socket address information for this client.
    pub fn sock_info(&self) -> SockInfo<'a> {
        unsafe { SockInfo::from_raw(mk_tcp_client_get_sock_info(self.0)) }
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
        let len =
            c_int::try_from(data.len()).expect("TcpClientHandle::send slice exceeds c_int::MAX");
        unsafe {
            mk_tcp_client_send(self.0, data.as_ptr() as *const c_char, len);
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
        let len = c_int::try_from(data.len())
            .expect("TcpClientHandle::send_safe slice exceeds c_int::MAX");
        unsafe {
            mk_tcp_client_send_safe(self.0, data.as_ptr() as *const c_char, len);
        }
    }

    /// Thread-safe [`Buffer`] send: switches to the client's event thread before sending.
    pub fn send_buffer_safe(&self, buffer: &Buffer) {
        unsafe { mk_tcp_client_send_buffer_safe(self.0, buffer.inner()) }
    }

    /// Attaches typed user data to this client.
    pub fn set_user_data<T: Send + Sync + 'static>(&self, data: T) {
        store_user_data(self.0 as usize, data, |tombstone| unsafe {
            if mk_tcp_client_get_user_data(self.0).is_null() {
                mk_tcp_client_set_user_data2(self.0, tombstone, Some(free_user_data_tombstone));
            } else {
                let _ = Box::from_raw(tombstone as *mut usize);
            }
        });
    }

    /// Reads previously attached user data of type `T` if present and matching.
    pub fn with_user_data<T: 'static, R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        read_user_data(self.0 as usize, f)
    }
}

type TcpClientStatusCb = Arc<dyn for<'a> Fn(TcpClientHandle<'a>, i32, String) + Send + Sync>;
type TcpClientDataCb = Arc<dyn for<'a> Fn(TcpClientHandle<'a>, Buffer) + Send + Sync>;
type TcpClientManagerCb = Arc<dyn for<'a> Fn(TcpClientHandle<'a>) + Send + Sync>;

#[derive(Default)]
struct TcpClientCallbacks {
    on_connect: Option<TcpClientStatusCb>,
    on_disconnect: Option<TcpClientStatusCb>,
    on_data: Option<TcpClientDataCb>,
    on_manager: Option<TcpClientManagerCb>,
}

static TCP_CLIENT_CALLBACKS: LazyLock<RwLock<HashMap<usize, Arc<TcpClientCallbacks>>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

extern "C" fn on_tcp_client_connect(client: mk_tcp_client, code: c_int, msg: *const c_char) {
    crate::ffi_guard(|| {
        let cb = TCP_CLIENT_CALLBACKS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(client as usize))
            .and_then(|c| c.on_connect.clone());
        if let Some(cb) = cb {
            let msg = unsafe { const_ptr_to_string!(msg) };
            cb(TcpClientHandle(client, PhantomData), code, msg);
        }
    });
}

extern "C" fn on_tcp_client_disconnect(client: mk_tcp_client, code: c_int, msg: *const c_char) {
    crate::ffi_guard(|| {
        let cb = TCP_CLIENT_CALLBACKS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(client as usize))
            .and_then(|c| c.on_disconnect.clone());
        if let Some(cb) = cb {
            let msg = unsafe { const_ptr_to_string!(msg) };
            cb(TcpClientHandle(client, PhantomData), code, msg);
        }
    });
}

extern "C" fn on_tcp_client_data(client: mk_tcp_client, buffer: mk_buffer) {
    crate::ffi_guard(|| {
        let cb = TCP_CLIENT_CALLBACKS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(client as usize))
            .and_then(|c| c.on_data.clone());
        if let Some(cb) = cb {
            // ZLMediaKit passes a stack-allocated shared_ptr address; retain a reference.
            let buf = unsafe { Buffer::from_raw_ref(buffer) };
            cb(TcpClientHandle(client, PhantomData), buf);
        }
    });
}

extern "C" fn on_tcp_client_manager(client: mk_tcp_client) {
    crate::ffi_guard(|| {
        let cb = TCP_CLIENT_CALLBACKS
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(client as usize))
            .and_then(|c| c.on_manager.clone());
        if let Some(cb) = cb {
            cb(TcpClientHandle(client, PhantomData));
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
        cb: impl for<'a> Fn(TcpClientHandle<'a>, i32, String) + Send + Sync + 'static,
    ) -> Self {
        self.callbacks.on_connect = Some(Arc::new(cb));
        self
    }

    pub fn on_disconnect(
        mut self,
        cb: impl for<'a> Fn(TcpClientHandle<'a>, i32, String) + Send + Sync + 'static,
    ) -> Self {
        self.callbacks.on_disconnect = Some(Arc::new(cb));
        self
    }

    pub fn on_data(
        mut self,
        cb: impl for<'a> Fn(TcpClientHandle<'a>, Buffer) + Send + Sync + 'static,
    ) -> Self {
        self.callbacks.on_data = Some(Arc::new(cb));
        self
    }

    pub fn on_manager(
        mut self,
        cb: impl for<'a> Fn(TcpClientHandle<'a>) + Send + Sync + 'static,
    ) -> Self {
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
    /// Returns a borrowed handle tied to the lifetime of this client.
    pub fn handle(&self) -> TcpClientHandle<'_> {
        TcpClientHandle(self.0, PhantomData)
    }

    /// Returns socket address information for this client.
    pub fn sock_info(&self) -> SockInfo<'_> {
        unsafe { SockInfo::from_raw(mk_tcp_client_get_sock_info(self.0)) }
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
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(self.0 as usize));
    }
}

unsafe impl Send for TcpClient {}
unsafe impl Sync for TcpClient {}
