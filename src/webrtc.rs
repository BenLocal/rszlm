use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr, player::ProxyPlayer};

pub fn rtc_server_start(port: u16) {
    unsafe {
        mk_rtc_server_start(port);
    }
}

/// 启动 WebRTC 信令服务器（websocket）。返回 0 失败，非 0 为端口号。
pub fn signaling_server_start(port: u16, ssl: bool) -> u16 {
    unsafe { mk_signaling_server_start(port, ssl as i32) }
}

/// 启动 ICE 服务器。返回 0 失败，非 0 为端口号。
pub fn ice_server_start(port: u16) -> u16 {
    unsafe { mk_ice_server_start(port) }
}

/// get answer sdp
/// - return (answer, err)
pub type WebrtcAnswerSdpCallbackFn = Box<dyn Fn(Option<String>, Option<String>) + 'static>;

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
        let cb: &WebrtcAnswerSdpCallbackFn = unsafe { std::mem::transmute(user_data) };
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

/// 房间保活结果回调 `(room_key, err)`：err 为 None 表示成功。
type OnRoomKeeperResultCallbackFn =
    Box<dyn FnMut(Option<String>, Option<String>) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_room_keeper_cb, OnRoomKeeperResultCallbackFn);

extern "C" fn on_room_keeper_result(
    user_data: *mut ::std::os::raw::c_void,
    room_key: *const ::std::os::raw::c_char,
    err: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnRoomKeeperResultCallbackFn = std::mem::transmute(user_data);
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

/// 作为 WebRTC-Peer 向信令服务器注册房间并保活。
/// 回调 `(room_key, err)`：成功时 room_key 有值（用于 [`del_room_keeper`]），失败时 err 有值。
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

/// 注销 [`add_room_keeper`] 注册的房间。回调含义同 add。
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

// mk_webrtc_list_room_keeper / mk_webrtc_list_rooms 的回调没有 user_data，
// 但 ZLM 实现是调用栈内同步遍历注册表（s_rooms.for_each），故用线程本地
// 累加器接收；每条数据是 strdup 出来的 JSON，拷贝后需 mk_free 释放。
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

/// 列出本端注册的全部房间保活信息（每项为一段 JSON）。
pub fn list_room_keepers() -> Vec<String> {
    ROOM_LIST_SLOT.with(|slot| slot.borrow_mut().clear());
    unsafe { mk_webrtc_list_room_keeper(Some(on_room_list_data)) };
    ROOM_LIST_SLOT.with(|slot| std::mem::take(&mut *slot.borrow_mut()))
}

/// 信令服务器侧：列出全部已注册房间（每项为一段 JSON）。
pub fn list_rooms() -> Vec<String> {
    ROOM_LIST_SLOT.with(|slot| slot.borrow_mut().clear());
    unsafe { mk_webrtc_list_rooms(Some(on_room_list_data)) };
    ROOM_LIST_SLOT.with(|slot| std::mem::take(&mut *slot.borrow_mut()))
}

// mk_webrtc_get_proxy_player_info 的回调既没有 user_data、成功路径又是异步
// （getTransportInfo 回调在 transport 线程触发），只能用全局 FIFO 配对。
// 并发调用时应答顺序理论上可能与请求顺序不一致（C API 限制），本 API 通常
// 仅用于诊断，串行调用即可规避。
static PROXY_INFO_QUEUE: once_cell::sync::Lazy<
    std::sync::Mutex<std::collections::VecDeque<ProxyPlayerInfoCallbackFn>>,
> = once_cell::sync::Lazy::new(|| std::sync::Mutex::new(std::collections::VecDeque::new()));

type ProxyPlayerInfoCallbackFn = Box<dyn FnOnce(Result<String, String>) + Send + 'static>;

extern "C" fn on_proxy_player_info(
    info_json: *const ::std::os::raw::c_char,
    err: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| unsafe {
        let cb = PROXY_INFO_QUEUE.lock().unwrap().pop_front();
        if let Some(cb) = cb {
            // 注意：C 侧的字符串有的是 strdup、有的是静态字面量，无法区分，
            // 故只拷贝不释放（上游实现的固有小额泄漏）。
            let result = if !info_json.is_null() {
                Ok(const_ptr_to_string!(info_json))
            } else {
                Err(const_ptr_to_string!(err))
            };
            cb(result);
        }
    });
}

/// 获取 WebRTC 类型拉流代理的 transport 信息（JSON）。
/// 回调可能在 ZLM 线程异步触发；并发调用见模块内注释的顺序性说明。
pub fn get_proxy_player_info<T>(player: &ProxyPlayer, cb: T)
where
    T: FnOnce(Result<String, String>) + Send + 'static,
{
    PROXY_INFO_QUEUE.lock().unwrap().push_back(Box::new(cb));
    unsafe { mk_webrtc_get_proxy_player_info(player.inner(), Some(on_proxy_player_info)) }
}
