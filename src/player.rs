use std::collections::HashMap;

use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr, init::EnvIni, obj::Track};

pub struct ProxyPlayer(mk_proxy_player);

impl From<mk_proxy_player> for ProxyPlayer {
    fn from(sender: mk_proxy_player) -> Self {
        ProxyPlayer(sender)
    }
}

impl ProxyPlayer {
    #[allow(dead_code)]
    pub(crate) fn inner(&self) -> mk_proxy_player {
        self.0
    }

    pub fn set_options(&self, key: &str, val: &str) {
        let key = const_str_to_ptr!(key);
        let val = const_str_to_ptr!(val);
        unsafe { mk_proxy_player_set_option(self.0, key.as_ptr(), val.as_ptr()) }
    }

    pub fn play(&self, url: &str) {
        let url = const_str_to_ptr!(url);
        unsafe { mk_proxy_player_play(self.0, url.as_ptr()) };
    }

    pub fn total_reader_count(&self) -> i32 {
        unsafe { mk_proxy_player_total_reader_count(self.0) }
    }

    pub fn on_close<T>(&self, cb: T)
    where
        // ZLMediaKit invokes this on its own poller thread, so the closure
        // must be safe to move to / share across threads.
        T: FnMut(i32, String, i32) + Send + Sync + 'static,
    {
        self.on_close_inner(Box::new(cb))
    }

    fn on_close_inner(&self, cb: OnCloseCallbackFn) {
        unsafe {
            // `*_on_close2` ties the boxed closure to ZLMediaKit's shared_ptr
            // deleter, so it is freed on re-register and on player destruction.
            mk_proxy_player_set_on_close2(
                self.0,
                Some(proxy_player_on_close),
                box_to_mut_void_ptr!(cb),
                Some(free_on_close_cb),
            )
        }
    }

    /// 拉流结果回调 `(err, what, sys_err)`，err == 0 表示成功；重试也会触发。
    pub fn on_play_result<T>(&self, cb: T)
    where
        T: FnMut(i32, String, i32) + Send + Sync + 'static,
    {
        let cb: OnCloseCallbackFn = Box::new(cb);
        unsafe {
            mk_proxy_player_set_on_play_result(
                self.0,
                Some(proxy_player_on_close),
                box_to_mut_void_ptr!(cb),
                Some(free_on_close_cb),
            )
        }
    }
}

impl Drop for ProxyPlayer {
    fn drop(&mut self) {
        unsafe {
            mk_proxy_player_release(self.0);
        }
    }
}

unsafe impl Sync for ProxyPlayer {}
unsafe impl Send for ProxyPlayer {}

#[derive(Default)]
pub struct ProxyPlayerBuilder {
    vhost: String,
    app: String,
    stream: String,
    hls_enabled: bool,
    mp4_enabled: bool,
    retry_count: Option<i32>,
    ini: Option<EnvIni>,
    options: HashMap<String, String>,
}

impl ProxyPlayerBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn vhost(mut self, vhost: &str) -> Self {
        self.vhost = vhost.to_string();
        self
    }

    pub fn app(mut self, app: &str) -> Self {
        self.app = app.to_string();
        self
    }

    pub fn stream(mut self, stream: &str) -> Self {
        self.stream = stream.to_string();
        self
    }

    pub fn hls_enabled(mut self, hls_enabled: bool) -> Self {
        self.hls_enabled = hls_enabled;
        self
    }

    pub fn mp4_enabled(mut self, mp4_enabled: bool) -> Self {
        self.mp4_enabled = mp4_enabled;
        self
    }

    /// Add option
    /// key:
    ///     - net_adapter
    ///     - rtp_type：rtsp播放方式:RTP_TCP = 0, RTP_UDP = 1, RTP_MULTICAST = 2
    ///     - rtsp_user： rtsp播放用户名
    ///     - rtsp_pwd： rtsp播放密码
    ///     - protocol_timeout_ms
    ///     - media_timeout_ms
    ///     - beat_interval_ms
    ///     - rtsp_speed
    pub fn add_option(mut self, key: &str, val: &str) -> Self {
        self.options.insert(key.to_string(), val.to_string());
        self
    }

    /// 拉流失败重试次数；-1 为一直重试（对应 create3/create4）。
    pub fn retry_count(mut self, retry_count: i32) -> Self {
        self.retry_count = Some(retry_count);
        self
    }

    /// 以 ini 配置创建（对应 create2/create4）。注意此路径下 hls/mp4 开关等
    /// 都从 ini 里取（enable_hls/enable_mp4 …），`hls_enabled`/`mp4_enabled` 字段不生效。
    pub fn ini(mut self, ini: EnvIni) -> Self {
        self.ini = Some(ini);
        self
    }

    pub fn build(self) -> ProxyPlayer {
        let tmp = ProxyPlayer(unsafe {
            let vhost = const_str_to_ptr!(self.vhost);
            let app = const_str_to_ptr!(self.app);
            let stream = const_str_to_ptr!(self.stream);
            match (&self.ini, self.retry_count) {
                (Some(ini), retry) => mk_proxy_player_create4(
                    vhost.as_ptr(),
                    app.as_ptr(),
                    stream.as_ptr(),
                    *ini.as_ref(),
                    retry.unwrap_or(-1),
                ),
                (None, Some(retry)) => mk_proxy_player_create3(
                    vhost.as_ptr(),
                    app.as_ptr(),
                    stream.as_ptr(),
                    self.hls_enabled as i32,
                    self.mp4_enabled as i32,
                    retry,
                ),
                (None, None) => mk_proxy_player_create(
                    vhost.as_ptr(),
                    app.as_ptr(),
                    stream.as_ptr(),
                    self.hls_enabled as i32,
                    self.mp4_enabled as i32,
                ),
            }
        });

        if !self.options.is_empty() {
            for (key, val) in self.options {
                tmp.set_options(&key, &val);
            }
        }

        tmp
    }
}

pub type OnCloseCallbackFn = Box<dyn FnMut(i32, String, i32) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_on_close_cb, OnCloseCallbackFn);

extern "C" fn proxy_player_on_close(
    user_data: *mut ::std::os::raw::c_void,
    err: ::std::os::raw::c_int,
    what: *const ::std::os::raw::c_char,
    sys_err: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnCloseCallbackFn = std::mem::transmute(user_data);
        cb(err, const_ptr_to_string!(what), sys_err);
    });
}

/// 拉流播放器（mk_player）：拉取 rtsp/rtmp/hls 等 url，从
/// [`on_result`](Player::on_result) 拿到 [`Track`] 后用
/// [`Track::add_delegate`](crate::obj::Track::add_delegate) 消费帧数据。
pub struct Player(mk_player);

impl Player {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(unsafe { mk_player_create() })
    }

    /// 播放前设置选项，key 同 ProxyPlayer（net_adapter/rtp_type/rtsp_user/rtsp_pwd/
    /// protocol_timeout_ms/media_timeout_ms/beat_interval_ms/wait_track_ready 等）。
    pub fn set_option(&self, key: &str, val: &str) {
        let key = const_str_to_ptr!(key);
        let val = const_str_to_ptr!(val);
        unsafe { mk_player_set_option(self.0, key.as_ptr(), val.as_ptr()) }
    }

    /// 开始播放 url（可多次调用实现重连）。
    pub fn play(&self, url: &str) {
        let url = const_str_to_ptr!(url);
        unsafe { mk_player_play(self.0, url.as_ptr()) }
    }

    /// 暂停/恢复（点播场景）。
    pub fn pause(&self, pause: bool) {
        unsafe { mk_player_pause(self.0, pause as i32) }
    }

    /// 倍速播放（点播场景），0.5/1.0/2.0…
    pub fn speed(&self, speed: f32) {
        unsafe { mk_player_speed(self.0, speed) }
    }

    /// 按进度比例 seek（0.0 ~ 1.0，点播场景）。
    pub fn seek_to(&self, progress: f32) {
        unsafe { mk_player_seekto(self.0, progress) }
    }

    /// 按秒位置 seek（点播场景）。
    pub fn seek_to_pos(&self, pos_seconds: i32) {
        unsafe { mk_player_seekto_pos(self.0, pos_seconds) }
    }

    /// 总时长（秒）；直播返回 0。
    pub fn duration(&self) -> f32 {
        unsafe { mk_player_duration(self.0) }
    }

    /// 播放进度比例（0.0 ~ 1.0）。
    pub fn progress(&self) -> f32 {
        unsafe { mk_player_progress(self.0) }
    }

    /// 播放进度位置（秒）。
    pub fn progress_pos(&self) -> i32 {
        unsafe { mk_player_progress_pos(self.0) }
    }

    /// 丢包率，仅 rtsp 播放时有效；`track_type` 0 视频 / 1 音频。
    /// 无对应 track 或未知时返回负值（无效）。
    pub fn loss_rate(&self, track_type: i32) -> f32 {
        unsafe { mk_player_loss_rate(self.0, track_type) }
    }

    /// 播放结果回调 `(err_code, err_msg, tracks)`：err_code == 0 时携带可用 Track。
    pub fn on_result<T>(&self, cb: T)
    where
        T: FnMut(i32, String, Vec<Track>) + Send + Sync + 'static,
    {
        let cb: OnPlayerEventCallbackFn = Box::new(cb);
        unsafe {
            mk_player_set_on_result2(
                self.0,
                Some(on_player_event),
                box_to_mut_void_ptr!(cb),
                Some(free_player_event_cb),
            )
        }
    }

    /// 播放中断回调 `(err_code, err_msg, tracks)`。
    pub fn on_shutdown<T>(&self, cb: T)
    where
        T: FnMut(i32, String, Vec<Track>) + Send + Sync + 'static,
    {
        let cb: OnPlayerEventCallbackFn = Box::new(cb);
        unsafe {
            mk_player_set_on_shutdown2(
                self.0,
                Some(on_player_event),
                box_to_mut_void_ptr!(cb),
                Some(free_player_event_cb),
            )
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe { mk_player_release(self.0) }
    }
}

// ZLM MediaPlayer 的 C API（play/pause/seek 等）内部转发到 poller 线程执行，
// 跨线程调用安全，与 Media/ProxyPlayer 同等对待。
unsafe impl Send for Player {}
unsafe impl Sync for Player {}

type OnPlayerEventCallbackFn = Box<dyn FnMut(i32, String, Vec<Track>) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_player_event_cb, OnPlayerEventCallbackFn);

extern "C" fn on_player_event(
    user_data: *mut ::std::os::raw::c_void,
    err_code: ::std::os::raw::c_int,
    err_msg: *const ::std::os::raw::c_char,
    tracks: *mut mk_track,
    track_count: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnPlayerEventCallbackFn = std::mem::transmute(user_data);
        let mut list = Vec::new();
        if !tracks.is_null() {
            for i in 0..track_count.max(0) as usize {
                let t = *tracks.add(i);
                if !t.is_null() {
                    // 回调入参归调用方所有：加引用交给闭包，Track Drop 时减引用
                    list.push(Track::from_raw_ref(t));
                }
            }
        }
        cb(err_code, const_ptr_to_string!(err_msg), list);
    });
}

pub struct Mp4ProxyPlayer;

impl Mp4ProxyPlayer {
    pub fn new(
        vhost: &str,
        app: &str,
        stream: &str,
        file_path: &str,
        file_repeat: i32,
        ini: Option<EnvIni>,
    ) {
        unsafe {
            let vhost = const_str_to_ptr!(vhost);
            let app = const_str_to_ptr!(app);
            let stream = const_str_to_ptr!(stream);
            let file_path = const_str_to_ptr!(file_path);
            match ini {
                Some(ini) => mk_load_mp4_file2(
                    vhost.as_ptr(),
                    app.as_ptr(),
                    stream.as_ptr(),
                    file_path.as_ptr(),
                    file_repeat,
                    *ini.as_ref(),
                ),
                None => mk_load_mp4_file(
                    vhost.as_ptr(),
                    app.as_ptr(),
                    stream.as_ptr(),
                    file_path.as_ptr(),
                    file_repeat,
                ),
            }
        }
    }
}
