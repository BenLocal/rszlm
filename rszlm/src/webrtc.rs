use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr, player::ProxyPlayer};

pub fn rtc_server_start(port: u16) -> u16 {
    unsafe { mk_rtc_server_start(port) }
}

/// Starts the WebRTC signaling server (WebSocket). Returns `0` on failure, or the bound port.
pub fn signaling_server_start(port: u16, ssl: bool) -> u16 {
    unsafe { mk_signaling_server_start(port, ssl as i32) }
}

/// Starts the ICE server.
///
/// Note: upstream `mk_ice_server_start` currently always returns `0` even when starting succeeds.
pub fn ice_server_start(port: u16) -> u16 {
    unsafe { mk_ice_server_start(port) }
}

/// get answer sdp
/// - return (answer, err)
pub type WebrtcAnswerSdpCallbackFn =
    Box<dyn Fn(Option<String>, Option<String>) + Send + Sync + 'static>;

pub fn get_answer_sdp(cb: WebrtcAnswerSdpCallbackFn, typ: &str, offer: &str, url: &str) {
    let typ = const_str_to_ptr!(typ);
    let offer = const_str_to_ptr!(offer);
    let url = const_str_to_ptr!(url);
    unsafe {
        mk_webrtc_get_answer_sdp2(
            box_to_mut_void_ptr!(cb),
            Some(free_answer_sdp_cb),
            Some(on_webrtc_get_answer_sdp),
            typ.as_ptr(),
            offer.as_ptr(),
            url.as_ptr(),
        );
    }
}

crate::free_boxed_cb!(free_answer_sdp_cb, WebrtcAnswerSdpCallbackFn);
extern "C" fn on_webrtc_get_answer_sdp(
    user_data: *mut ::std::os::raw::c_void,
    answer: *const ::std::os::raw::c_char,
    err: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| {
        let cb: &WebrtcAnswerSdpCallbackFn =
            unsafe { &*(user_data as *const WebrtcAnswerSdpCallbackFn) };
        let answer = if answer.is_null() {
            None
        } else {
            unsafe { Some(const_ptr_to_string!(answer)) }
        };

        let err = if err.is_null() {
            None
        } else {
            unsafe { Some(const_ptr_to_string!(err)) }
        };

        cb(answer, err);
    });
}

/// Room keep-alive result callback `(room_key, err)`: `err == None` indicates success.
type OnRoomKeeperResultCallbackFn =
    Box<dyn FnMut(Option<String>, Option<String>) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_room_keeper_cb, OnRoomKeeperResultCallbackFn);

extern "C" fn on_room_keeper_result(
    user_data: *mut ::std::os::raw::c_void,
    room_key: *const ::std::os::raw::c_char,
    err: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnRoomKeeperResultCallbackFn =
            &mut *(user_data as *mut OnRoomKeeperResultCallbackFn);
        let room_key = if room_key.is_null() {
            None
        } else {
            Some(const_ptr_to_string!(room_key))
        };
        let err = if err.is_null() {
            None
        } else {
            Some(const_ptr_to_string!(err))
        };
        cb(room_key, err);
    });
}

/// Registers and keeps alive a room as a WebRTC-Peer with the signaling server.
/// Callback `(room_key, err)`: on success `room_key` is populated (pass to [`del_room_keeper`]);
/// on failure `err` is populated.
pub fn add_room_keeper<T>(room_id: &str, server_host: &str, server_port: u16, ssl: bool, cb: T)
where
    T: FnMut(Option<String>, Option<String>) + Send + Sync + 'static,
{
    let room_id = const_str_to_ptr!(room_id);
    let server_host = const_str_to_ptr!(server_host);
    let cb: OnRoomKeeperResultCallbackFn = Box::new(cb);
    unsafe {
        mk_webrtc_add_room_keeper2(
            room_id.as_ptr(),
            server_host.as_ptr(),
            server_port,
            ssl as i32,
            Some(on_room_keeper_result),
            box_to_mut_void_ptr!(cb),
            Some(free_room_keeper_cb),
        )
    }
}

/// Unregisters a room created by [`add_room_keeper`]. Callback semantics match `add_room_keeper`.
pub fn del_room_keeper<T>(room_key: &str, cb: T)
where
    T: FnMut(Option<String>, Option<String>) + Send + Sync + 'static,
{
    let room_key = const_str_to_ptr!(room_key);
    let cb: OnRoomKeeperResultCallbackFn = Box::new(cb);
    unsafe {
        mk_webrtc_del_room_keeper2(
            room_key.as_ptr(),
            Some(on_room_keeper_result),
            box_to_mut_void_ptr!(cb),
            Some(free_room_keeper_cb),
        )
    }
}

// `mk_webrtc_list_room_keeper` and `mk_webrtc_list_rooms` take no `user_data`,
// and ZLMediaKit iterates synchronously on the calling stack (`s_rooms.for_each`),
// so a thread-local Vec collects the results; each item is `strdup`'d JSON freed via `mk_free`.
thread_local! {
    static ROOM_LIST_SLOT: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

extern "C" fn on_room_list_data(data: *const ::std::os::raw::c_char) {
    crate::ffi_guard(|| unsafe {
        if !data.is_null() {
            let item = const_ptr_to_string!(data);
            ROOM_LIST_SLOT.with(|slot| slot.borrow_mut().push(item));
            mk_free(data as *mut ::std::os::raw::c_void);
        }
    });
}

/// Lists all locally registered room keepers (each entry is a JSON string).
pub fn list_room_keepers() -> Vec<String> {
    ROOM_LIST_SLOT.with(|slot| slot.borrow_mut().clear());
    unsafe { mk_webrtc_list_room_keeper(Some(on_room_list_data)) };
    ROOM_LIST_SLOT.with(|slot| std::mem::take(&mut *slot.borrow_mut()))
}

/// Signaling-server side: lists all registered rooms (each entry is a JSON string).
pub fn list_rooms() -> Vec<String> {
    ROOM_LIST_SLOT.with(|slot| slot.borrow_mut().clear());
    unsafe { mk_webrtc_list_rooms(Some(on_room_list_data)) };
    ROOM_LIST_SLOT.with(|slot| std::mem::take(&mut *slot.borrow_mut()))
}

// The C callback has no user_data. Only one request can be in flight, even
// when synchronous and asynchronous callers share the same process.
type ProxyInfoCallback = Box<dyn FnOnce(Result<String, String>) + Send>;
type StartQuery = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct ProxyInfoQueue {
    pending: std::collections::VecDeque<(StartQuery, ProxyInfoCallback)>,
    active: Option<ProxyInfoCallback>,
    driving: bool,
}

static PROXY_INFO: std::sync::LazyLock<std::sync::Mutex<ProxyInfoQueue>> =
    std::sync::LazyLock::new(Default::default);

fn proxy_info_queue() -> std::sync::MutexGuard<'static, ProxyInfoQueue> {
    PROXY_INFO.lock().unwrap_or_else(|e| e.into_inner())
}

fn enqueue_query(start: StartQuery, cb: ProxyInfoCallback) {
    proxy_info_queue().pending.push_back((start, cb));
    drive_queries();
}

fn drive_queries() {
    let mut queue = proxy_info_queue();
    if queue.driving {
        return;
    }
    queue.driving = true;
    while queue.active.is_none() {
        let Some((start, cb)) = queue.pending.pop_front() else {
            break;
        };
        queue.active = Some(cb);
        // Errors can call back inline. Let this loop drain synchronous results
        // without recursing or holding the lock across C or user code.
        drop(queue);
        start();
        queue = proxy_info_queue();
    }
    queue.driving = false;
}

fn complete_query(result: Result<String, String>) {
    let cb = proxy_info_queue().active.take();
    if let Some(cb) = cb {
        crate::ffi_guard(|| cb(result));
        drive_queries();
    }
}

extern "C" fn on_proxy_player_info(
    info_json: *const ::std::os::raw::c_char,
    err: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| unsafe {
        // C returns both static and allocated strings without an ownership tag.
        complete_query(if !info_json.is_null() {
            Ok(const_ptr_to_string!(info_json))
        } else {
            Err(const_ptr_to_string!(err))
        });
    });
}

/// Queries transport info (JSON) for a WebRTC proxy player.
/// Requests run serially across the process and retain the player until completion.
/// The callback may run inline or on a ZLMediaKit thread.
pub fn get_proxy_player_info<T>(player: &ProxyPlayer, cb: T)
where
    T: FnOnce(Result<String, String>) + Send + 'static,
{
    let player = player.retain();
    let keep_alive = player.retain();
    enqueue_query(
        Box::new(move || unsafe {
            mk_webrtc_get_proxy_player_info(player.inner(), Some(on_proxy_player_info))
        }),
        Box::new(move |result| {
            let _player = keep_alive;
            cb(result);
        }),
    );
}

#[cfg(test)]
#[test]
fn proxy_info_serializes_delayed_and_inline_results() {
    let (tx, rx) = std::sync::mpsc::channel();
    let first = tx.clone();
    enqueue_query(Box::new(|| {}), Box::new(move |r| first.send(r).unwrap()));
    let second = tx.clone();
    enqueue_query(
        Box::new(|| complete_query(Err("second".into()))),
        Box::new(move |r| second.send(r).unwrap()),
    );
    enqueue_query(
        Box::new(|| complete_query(Ok("third".into()))),
        Box::new(move |r| tx.send(r).unwrap()),
    );
    assert!(rx.try_recv().is_err());
    complete_query(Ok("first".into()));
    assert_eq!(rx.try_recv().unwrap(), Ok("first".into()));
    assert_eq!(rx.try_recv().unwrap(), Err("second".into()));
    assert_eq!(rx.try_recv().unwrap(), Ok("third".into()));
}
