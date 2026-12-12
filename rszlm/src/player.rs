use std::collections::HashMap;

use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr, init::EnvIni, obj::Track};

pub struct ProxyPlayer(std::sync::Arc<ProxyHandle>);

struct ProxyHandle {
    raw: mk_proxy_player,
}

impl From<mk_proxy_player> for ProxyPlayer {
    fn from(sender: mk_proxy_player) -> Self {
        Self(std::sync::Arc::new(ProxyHandle { raw: sender }))
    }
}

impl ProxyPlayer {
    // A queued query must retain the native handle until its callback completes.
    #[cfg(feature = "webrtc")]
    pub(crate) fn retain(&self) -> Self {
        Self(self.0.clone())
    }

    pub(crate) fn inner(&self) -> mk_proxy_player {
        self.0.raw
    }

    pub fn set_options(&self, key: &str, val: &str) {
        let key = const_str_to_ptr!(key);
        let val = const_str_to_ptr!(val);
        unsafe { mk_proxy_player_set_option(self.inner(), key.as_ptr(), val.as_ptr()) }
    }

    pub fn play(&self, url: &str) {
        let url = const_str_to_ptr!(url);
        unsafe { mk_proxy_player_play(self.inner(), url.as_ptr()) };
    }

    pub fn total_reader_count(&self) -> i32 {
        unsafe { mk_proxy_player_total_reader_count(self.inner()) }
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
                self.inner(),
                Some(proxy_player_on_close),
                box_to_mut_void_ptr!(cb),
                Some(free_on_close_cb),
            )
        }
    }

    /// Stream-pull result callback `(err, what, sys_err)`, where `err == 0` indicates success; also fires on retries.
    pub fn on_play_result<T>(&self, cb: T)
    where
        T: FnMut(i32, String, i32) + Send + Sync + 'static,
    {
        let cb: OnCloseCallbackFn = Box::new(cb);
        unsafe {
            mk_proxy_player_set_on_play_result(
                self.inner(),
                Some(proxy_player_on_close),
                box_to_mut_void_ptr!(cb),
                Some(free_on_close_cb),
            )
        }
    }
}

impl Drop for ProxyHandle {
    fn drop(&mut self) {
        unsafe {
            mk_proxy_player_release(self.raw);
        }
    }
}

unsafe impl Sync for ProxyHandle {}
unsafe impl Send for ProxyHandle {}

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

impl Default for ProxyPlayerBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ProxyPlayerBuilder {
    pub fn new() -> Self {
        Self {
            vhost: crate::DEFAULT_VHOST.to_string(),
            app: String::new(),
            stream: String::new(),
            hls_enabled: false,
            mp4_enabled: false,
            retry_count: None,
            ini: None,
            options: HashMap::new(),
        }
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
    ///     - rtp_type: RTSP transport mode: RTP_TCP = 0, RTP_UDP = 1, RTP_MULTICAST = 2
    ///     - rtsp_user: RTSP username
    ///     - rtsp_pwd: RTSP password
    ///     - protocol_timeout_ms
    ///     - media_timeout_ms
    ///     - beat_interval_ms
    ///     - rtsp_speed
    pub fn add_option(mut self, key: &str, val: &str) -> Self {
        self.options.insert(key.to_string(), val.to_string());
        self
    }

    /// Number of pull retry attempts on failure; `-1` retries forever (maps to `create3`/`create4`).
    pub fn retry_count(mut self, retry_count: i32) -> Self {
        self.retry_count = Some(retry_count);
        self
    }

    /// Creates the proxy player with an `EnvIni` configuration (maps to `create2`/`create4`).
    /// Note that in this mode `enable_hls`/`enable_mp4`/etc. are read from `ini`, and
    /// `hls_enabled`/`mp4_enabled` on the builder are ignored.
    pub fn ini(mut self, ini: EnvIni) -> Self {
        self.ini = Some(ini);
        self
    }

    pub fn build(self) -> ProxyPlayer {
        let tmp = ProxyPlayer::from(unsafe {
            let vhost = const_str_to_ptr!(self.vhost);
            let app = const_str_to_ptr!(self.app);
            let stream = const_str_to_ptr!(self.stream);
            match (&self.ini, self.retry_count) {
                (Some(ini), Some(retry)) => mk_proxy_player_create4(
                    vhost.as_ptr(),
                    app.as_ptr(),
                    stream.as_ptr(),
                    *ini.as_ref(),
                    retry,
                ),
                (Some(ini), None) => mk_proxy_player_create2(
                    vhost.as_ptr(),
                    app.as_ptr(),
                    stream.as_ptr(),
                    *ini.as_ref(),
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
        let cb: &mut OnCloseCallbackFn = &mut *(user_data as *mut OnCloseCallbackFn);
        cb(err, const_ptr_to_string!(what), sys_err);
    });
}

/// Stream-pull player (`mk_player`): pulls RTSP/RTMP/HLS URLs, receives [`Track`]s in
/// [`on_result`](Player::on_result), and consumes frames via
/// [`Track::add_delegate`](crate::obj::Track::add_delegate).
pub struct Player(mk_player);

impl Player {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(unsafe { mk_player_create() })
    }

    /// Sets an option before playback; keys match `ProxyPlayer` (`net_adapter`, `rtp_type`,
    /// `rtsp_user`, `rtsp_pwd`, `protocol_timeout_ms`, `media_timeout_ms`, `beat_interval_ms`,
    /// `wait_track_ready`, etc.).
    pub fn set_option(&self, key: &str, val: &str) {
        let key = const_str_to_ptr!(key);
        let val = const_str_to_ptr!(val);
        unsafe { mk_player_set_option(self.0, key.as_ptr(), val.as_ptr()) }
    }

    /// Starts playing `url` (can be called again to reconnect).
    pub fn play(&self, url: &str) {
        let url = const_str_to_ptr!(url);
        unsafe { mk_player_play(self.0, url.as_ptr()) }
    }

    /// Pauses or resumes playback (VOD scenarios).
    pub fn pause(&self, pause: bool) {
        unsafe { mk_player_pause(self.0, pause as i32) }
    }

    /// Sets playback speed (VOD scenarios), e.g. 0.5, 1.0, 2.0.
    pub fn speed(&self, speed: f32) {
        unsafe { mk_player_speed(self.0, speed) }
    }

    /// Seeks by normalized progress (`0.0..=1.0`, VOD scenarios).
    pub fn seek_to(&self, progress: f32) {
        unsafe { mk_player_seekto(self.0, progress) }
    }

    /// Seeks to a position in seconds (VOD scenarios).
    pub fn seek_to_pos(&self, pos_seconds: i32) {
        unsafe { mk_player_seekto_pos(self.0, pos_seconds) }
    }

    /// Total duration in seconds (`0.0` for live streams).
    pub fn duration(&self) -> f32 {
        unsafe { mk_player_duration(self.0) }
    }

    /// Current playback progress ratio (`0.0..=1.0`).
    pub fn progress(&self) -> f32 {
        unsafe { mk_player_progress(self.0) }
    }

    /// Current playback position in seconds.
    pub fn progress_pos(&self) -> i32 {
        unsafe { mk_player_progress_pos(self.0) }
    }

    /// Packet loss rate (valid for RTSP playback only); `track_type`: 0 video / 1 audio.
    /// Returns a negative value when the track is missing or unknown.
    pub fn loss_rate(&self, track_type: i32) -> f32 {
        unsafe { mk_player_loss_rate(self.0, track_type) }
    }

    /// Playback result callback `(err_code, err_msg, tracks)`: `tracks` are populated when `err_code == 0`.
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

    /// Playback shutdown/interruption callback `(err_code, err_msg, tracks)`.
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

// ZLMediaKit MediaPlayer's C API (play/pause/seek, etc.) marshals calls onto its poller
// thread internally, so cross-thread use is safe like `Media`/`ProxyPlayer`.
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
        let cb: &mut OnPlayerEventCallbackFn = &mut *(user_data as *mut OnPlayerEventCallbackFn);
        let mut list = Vec::new();
        if !tracks.is_null() {
            for i in 0..track_count.max(0) as usize {
                let t = *tracks.add(i);
                if !t.is_null() {
                    // Callback parameter is borrowed: retain a ref for the closure; `Track::drop` releases it.
                    list.push(Track::from_raw_ref(t));
                }
            }
        }
        cb(err_code, const_ptr_to_string!(err_msg), list);
    });
}

pub struct Mp4ProxyPlayer;

impl Mp4ProxyPlayer {
    #[allow(clippy::new_ret_no_self)]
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
