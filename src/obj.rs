use std::{
    cell::RefCell,
    collections::HashMap,
    os::raw::c_char,
    ptr::{self, null_mut},
};

use rszlm_sys::*;

use crate::{
    box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr,
    frame::Frame,
    init::EnvIni,
    media::{
        free_send_rtp_result_cb, on_send_rtp_result, OnSendRtpResultCallbackFn, RtpSendConType,
    },
};

#[derive(Debug)]
pub struct SockInfo(mk_sock_info);

impl SockInfo {
    pub fn peer_ip(&self) -> String {
        // `buf` must be a named local so it outlives the C call; using
        // `[0; 64].as_mut_ptr()` directly would dangle (the array temporary is
        // dropped at the end of the `let`, before the C write).
        let mut buf = [0u8; 64];
        unsafe { const_ptr_to_string!(mk_sock_info_peer_ip(self.0, buf.as_mut_ptr().cast())) }
    }

    pub fn peer_port(&self) -> u16 {
        unsafe { mk_sock_info_peer_port(self.0) }
    }

    pub fn local_ip(&self) -> String {
        // Named local (see `peer_ip`); 64 bytes matches ZLMediaKit's expected
        // buffer size and holds any IPv4/IPv6 textual address.
        let mut buf = [0u8; 64];
        unsafe { const_ptr_to_string!(mk_sock_info_local_ip(self.0, buf.as_mut_ptr().cast())) }
    }

    pub fn local_port(&self) -> u16 {
        unsafe { mk_sock_info_local_port(self.0) }
    }
}

impl From<mk_sock_info> for SockInfo {
    fn from(sender: mk_sock_info) -> Self {
        Self(sender)
    }
}

#[derive(Debug)]
pub struct MediaInfo(mk_media_info);

impl MediaInfo {
    pub fn params(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_info_get_params(self.0)) }
    }

    pub fn schema(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_info_get_schema(self.0)) }
    }

    pub fn vhost(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_info_get_vhost(self.0)) }
    }

    pub fn app(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_info_get_app(self.0)) }
    }

    pub fn stream(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_info_get_stream(self.0)) }
    }

    pub fn host(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_info_get_host(self.0)) }
    }

    pub fn port(&self) -> u16 {
        unsafe { mk_media_info_get_port(self.0) }
    }
}

impl From<mk_media_info> for MediaInfo {
    fn from(value: mk_media_info) -> Self {
        Self(value)
    }
}

#[derive(Debug)]
pub struct MediaSource(mk_media_source);

impl MediaSource {
    pub fn schema(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_source_get_schema(self.0)) }
    }

    pub fn app(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_source_get_app(self.0)) }
    }

    pub fn stream(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_source_get_stream(self.0)) }
    }

    pub fn reader_count(&self) -> i32 {
        unsafe { mk_media_source_get_reader_count(self.0) }
    }

    pub fn total_reader_count(&self) -> i32 {
        unsafe { mk_media_source_get_total_reader_count(self.0) }
    }

    pub fn track_count(&self) -> i32 {
        unsafe { mk_media_source_get_track_count(self.0) }
    }

    pub fn get_track(&self, index: i32) -> Option<Track> {
        unsafe {
            let track = mk_media_source_get_track(self.0, index);
            if track.is_null() {
                None
            } else {
                Some(Track(track))
            }
        }
    }

    pub fn close(&self, force: bool) -> bool {
        match unsafe { mk_media_source_close(self.0, force as i32) } {
            1 => true,
            _ => false,
        }
    }

    /// Starts sending this source as PS-RTP to `dst_url:dst_port` (GB28181 cascade forwarding of a registered stream).
    ///
    /// `ssrc` is a decimal string; pass `None` for `options` to use ZLMediaKit defaults. Thread-safe.
    pub fn start_send_rtp<T>(
        &self,
        dst_url: &str,
        dst_port: u16,
        ssrc: &str,
        con_type: RtpSendConType,
        options: Option<&EnvIni>,
        cb: T,
    ) where
        T: FnMut(u16, i32, String) + Send + Sync + 'static,
    {
        self.start_send_rtp_inner(dst_url, dst_port, ssrc, con_type, options, Box::new(cb));
    }

    fn start_send_rtp_inner(
        &self,
        dst_url: &str,
        dst_port: u16,
        ssrc: &str,
        con_type: RtpSendConType,
        options: Option<&EnvIni>,
        cb: OnSendRtpResultCallbackFn,
    ) {
        let dst_url = const_str_to_ptr!(dst_url);
        let ssrc = const_str_to_ptr!(ssrc);
        unsafe {
            match options {
                Some(ini) => mk_media_source_start_send_rtp4(
                    self.0,
                    dst_url.as_ptr(),
                    dst_port,
                    ssrc.as_ptr(),
                    con_type as i32,
                    *ini.as_ref(),
                    Some(on_send_rtp_result),
                    box_to_mut_void_ptr!(cb),
                    Some(free_send_rtp_result_cb),
                ),
                None => mk_media_source_start_send_rtp2(
                    self.0,
                    dst_url.as_ptr(),
                    dst_port,
                    ssrc.as_ptr(),
                    con_type as i32,
                    Some(on_send_rtp_result),
                    box_to_mut_void_ptr!(cb),
                    Some(free_send_rtp_result_cb),
                ),
            }
        }
    }

    /// Stops all PS-RTP sending for this source. Returns `true` if ZLMediaKit succeeded. Thread-safe.
    pub fn stop_send_rtp(&self) -> bool {
        unsafe { mk_media_source_stop_send_rtp(self.0) != 0 }
    }

    pub fn vhost(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_source_get_vhost(self.0)) }
    }

    /// Origin type (maps to ZLMediaKit `MediaOriginType`: 0 unknown / 1 rtmp_push / 2 rtsp_push /
    /// 3 rtp_push / 4 pull / 5 ffmpeg_pull / 6 mp4_vod / 7 device_chn / 8 rtc_push / 9 srt_push).
    pub fn origin_type(&self) -> i32 {
        unsafe { mk_media_source_get_origin_type(self.0) }
    }

    pub fn origin_type_str(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_source_get_origin_type_str(self.0)) }
    }

    pub fn origin_url(&self) -> String {
        unsafe { const_ptr_to_string!(mk_media_source_get_origin_url(self.0)) }
    }

    /// Creation time (Unix seconds).
    pub fn create_stamp(&self) -> u64 {
        unsafe { mk_media_source_get_create_stamp(self.0) }
    }

    /// Time-to-live with no readers (in seconds).
    pub fn alive_second(&self) -> u64 {
        unsafe { mk_media_source_get_alive_second(self.0) }
    }

    /// Bitrate / throughput in bytes per second.
    pub fn bytes_speed(&self) -> i32 {
        unsafe { mk_media_source_get_bytes_speed(self.0) }
    }

    /// Packet loss rate for the given track.
    pub fn track_loss(&self, track: &Track) -> f32 {
        unsafe { mk_media_source_get_track_loss(self.0, track.inner()) }
    }

    /// Returns whether the stream is currently recording (`record_type` maps to `Recorder::type`:
    /// 0 HLS / 1 MP4 / 2 HLS-fMP4 / 3 fMP4 live / 4 TS live).
    pub fn is_recording(&self, record_type: i32) -> bool {
        unsafe { mk_media_source_is_recording(self.0, record_type) != 0 }
    }

    /// Seeks to `stamp_ms` milliseconds (VOD scenarios).
    pub fn seek_to(&self, stamp_ms: u32) -> bool {
        unsafe { mk_media_source_seek_to(self.0, stamp_ms) != 0 }
    }

    /// Sets playback speed (VOD scenarios).
    pub fn set_speed(&self, speed: f32) {
        unsafe { mk_media_source_set_speed(self.0, speed) }
    }

    /// Broadcasts a WebRTC DataChannel message to all viewers of this source.
    pub fn broadcast_msg(&self, msg: &[u8]) -> bool {
        unsafe {
            mk_media_source_broadcast_msg(self.0, msg.as_ptr() as *const c_char, msg.len()) != 0
        }
    }

    /// Synchronously looks up a source by name and passes it to `cb`.
    ///
    /// ZLMediaKit invokes the callback synchronously on the current stack; the `&MediaSource`
    /// reference is only valid inside `cb`. Extract any needed data within the closure.
    pub fn find<F>(schema: &str, vhost: &str, app: &str, stream: &str, from_mp4: bool, cb: F)
    where
        F: FnOnce(Option<&MediaSource>),
    {
        extern "C" fn find_trampoline<F: FnOnce(Option<&MediaSource>)>(
            user_data: *mut ::std::os::raw::c_void,
            ctx: mk_media_source,
        ) {
            crate::ffi_guard(|| unsafe {
                let slot = &mut *(user_data as *mut Option<F>);
                if let Some(f) = slot.take() {
                    if ctx.is_null() {
                        f(None);
                    } else {
                        let src = MediaSource::from(ctx);
                        f(Some(&src));
                    }
                }
            });
        }

        let schema = const_str_to_ptr!(schema);
        let vhost = const_str_to_ptr!(vhost);
        let app = const_str_to_ptr!(app);
        let stream = const_str_to_ptr!(stream);
        let mut slot = Some(cb);
        unsafe {
            mk_media_source_find(
                schema.as_ptr(),
                vhost.as_ptr(),
                app.as_ptr(),
                stream.as_ptr(),
                from_mp4 as i32,
                &mut slot as *mut _ as *mut ::std::os::raw::c_void,
                Some(find_trampoline::<F>),
            )
        }
    }

    /// Synchronously iterates over all matching sources; pass `None` to leave a filter unset.
    /// The `&MediaSource` reference is only valid inside `cb`.
    pub fn for_each<F>(
        mut cb: F,
        schema: Option<&str>,
        vhost: Option<&str>,
        app: Option<&str>,
        stream: Option<&str>,
    ) where
        F: FnMut(&MediaSource),
    {
        extern "C" fn for_each_trampoline<F: FnMut(&MediaSource)>(
            user_data: *mut ::std::os::raw::c_void,
            ctx: mk_media_source,
        ) {
            crate::ffi_guard(|| unsafe {
                if !ctx.is_null() {
                    let cb = &mut *(user_data as *mut F);
                    let src = MediaSource::from(ctx);
                    cb(&src);
                }
            });
        }

        let schema = schema.map(|s| std::ffi::CString::new(s).unwrap());
        let vhost = vhost.map(|s| std::ffi::CString::new(s).unwrap());
        let app = app.map(|s| std::ffi::CString::new(s).unwrap());
        let stream = stream.map(|s| std::ffi::CString::new(s).unwrap());
        unsafe {
            mk_media_source_for_each(
                &mut cb as *mut _ as *mut ::std::os::raw::c_void,
                Some(for_each_trampoline::<F>),
                schema.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                vhost.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                app.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                stream.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            )
        }
    }

    pub(crate) fn inner(&self) -> mk_media_source {
        self.0
    }
}

impl From<mk_media_source> for MediaSource {
    fn from(value: mk_media_source) -> Self {
        Self(value)
    }
}

pub struct Track(mk_track);

impl Track {
    pub fn new(codec_id: CodecId, args: Option<CodecArgs>) -> Self {
        let mut args = match args {
            Some(CodecArgs::Video(v)) => codec_args {
                video: codec_args__bindgen_ty_1 {
                    width: v.width,
                    height: v.height,
                    fps: v.fps as i32,
                },
            },
            Some(CodecArgs::Audio(a)) => codec_args {
                audio: codec_args__bindgen_ty_2 {
                    channels: a.channels,
                    sample_rate: a.sample_rate,
                },
            },
            _ => codec_args {
                video: codec_args__bindgen_ty_1 {
                    width: 0,
                    height: 0,
                    fps: 0,
                },
            },
        };
        Self(unsafe { mk_track_create(codec_id.into(), &mut args) })
    }

    pub fn get_codec_id(&self) -> i32 {
        unsafe { mk_track_codec_id(self.0) }
    }

    pub fn get_codec_name(&self) -> String {
        unsafe { const_ptr_to_string!(mk_track_codec_name(self.0)) }
    }

    pub fn get_bit_rate(&self) -> i32 {
        unsafe { mk_track_bit_rate(self.0) }
    }

    pub fn is_video(&self) -> bool {
        unsafe { mk_track_is_video(self.0) == 1 }
    }

    pub fn video_width(&self) -> i32 {
        unsafe { mk_track_video_width(self.0) }
    }

    pub fn video_height(&self) -> i32 {
        unsafe { mk_track_video_height(self.0) }
    }

    pub fn video_fps(&self) -> i32 {
        unsafe { mk_track_video_fps(self.0) }
    }

    pub fn audio_sample_rate(&self) -> i32 {
        unsafe { mk_track_audio_sample_rate(self.0) }
    }

    pub fn audio_channel(&self) -> i32 {
        unsafe { mk_track_audio_channel(self.0) }
    }

    pub fn audio_sample_bit(&self) -> i32 {
        unsafe { mk_track_audio_sample_bit(self.0) }
    }

    /// Returns `true` if the track is ready (SPS/PPS and other metadata are complete).
    pub fn ready(&self) -> bool {
        unsafe { mk_track_ready(self.0) != 0 }
    }

    /// Total number of frames received so far.
    pub fn frames(&self) -> u64 {
        unsafe { mk_track_frames(self.0) }
    }

    /// Duration in milliseconds (VOD scenarios).
    pub fn duration(&self) -> u64 {
        unsafe { mk_track_duration(self.0) }
    }

    /// Total number of keyframes received (video track).
    pub fn video_key_frames(&self) -> u64 {
        unsafe { mk_track_video_key_frames(self.0) }
    }

    /// GOP size in frames (video track).
    pub fn video_gop_size(&self) -> i32 {
        unsafe { mk_track_video_gop_size(self.0) }
    }

    /// GOP interval in milliseconds (video track).
    pub fn video_gop_interval_ms(&self) -> i32 {
        unsafe { mk_track_video_gop_interval_ms(self.0) }
    }

    /// Feeds one frame into this track.
    pub fn input_frame(&self, frame: &Frame) {
        unsafe { mk_track_input_frame(self.0, frame.as_c_ptr()) }
    }

    /// Subscribes to frames emitted by this track; pass the returned tag to [`del_delegate`](Track::del_delegate).
    pub fn add_delegate<T>(&self, cb: T) -> TrackDelegateTag
    where
        T: FnMut(Frame) + Send + Sync + 'static,
    {
        self.add_delegate_inner(Box::new(cb))
    }

    fn add_delegate_inner(&self, cb: OnTrackFrameOutCallbackFn) -> TrackDelegateTag {
        TrackDelegateTag(unsafe {
            mk_track_add_delegate2(
                self.0,
                Some(on_track_frame_out),
                box_to_mut_void_ptr!(cb),
                Some(free_track_frame_out_cb),
            )
        })
    }

    /// Removes a frame delegate previously registered with [`add_delegate`](Track::add_delegate).
    pub fn del_delegate(&self, tag: TrackDelegateTag) {
        unsafe { mk_track_del_delegate(self.0, tag.0) }
    }

    /// Constructs a `Track` from a raw C callback argument (increments refcount; decrements on Drop).
    ///
    /// # Safety
    /// `ptr` must be a valid `mk_track` (typically a C callback parameter) that stays alive for this call.
    pub(crate) unsafe fn from_raw_ref(ptr: mk_track) -> Self {
        Self(mk_track_ref(ptr))
    }

    pub(crate) fn inner(&self) -> mk_track {
        self.0
    }
}

impl Clone for Track {
    fn clone(&self) -> Self {
        Self(unsafe { mk_track_ref(self.0) })
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        unsafe { mk_track_unref(self.0) }
    }
}

// `Track` wraps a reference-counted `shared_ptr` and ZLMediaKit's C++ methods
// (`add_delegate`, `input_frame`, etc.) synchronize internally, so sharing across threads is safe.
unsafe impl Send for Track {}
unsafe impl Sync for Track {}

/// Subscription handle returned by [`Track::add_delegate`].
pub struct TrackDelegateTag(*mut ::std::os::raw::c_void);

// Opaque handle passed back to `del_delegate`; safe to move across threads.
unsafe impl Send for TrackDelegateTag {}

type OnTrackFrameOutCallbackFn = Box<dyn FnMut(Frame) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_track_frame_out_cb, OnTrackFrameOutCallbackFn);

extern "C" fn on_track_frame_out(user_data: *mut ::std::os::raw::c_void, frame: mk_frame) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnTrackFrameOutCallbackFn = std::mem::transmute(user_data);
        // Callback parameter is borrowed: retain a ref for the closure; `Frame::drop` releases it.
        cb(Frame::from_raw_ref(frame));
    });
}

pub enum CodecArgs {
    Video(VideoCodecArgs),
    Audio(AudioCodecArgs),
}

pub struct VideoCodecArgs {
    pub width: i32,
    pub height: i32,
    /// frames per second
    /// codec_args struct in mk_track.h, fps is int
    /// I use f32 here to keep consistent with other places
    pub fps: f32,
}

pub struct AudioCodecArgs {
    pub channels: i32,
    pub sample_rate: i32,
}

#[derive(Debug)]
pub struct AuthInvoker(mk_auth_invoker, bool);

impl AuthInvoker {
    pub fn new(inner: mk_auth_invoker) -> Self {
        Self(inner, false)
    }

    pub fn allow(&self) {
        unsafe { mk_auth_invoker_do(self.0, ptr::null()) }
    }

    pub fn deny(&self, error: &str) {
        let error = const_str_to_ptr!(error);
        unsafe { mk_auth_invoker_do(self.0, error.as_ptr()) }
    }
}

impl Clone for AuthInvoker {
    fn clone(&self) -> Self {
        Self(unsafe { mk_auth_invoker_clone(self.0) }, true)
    }
}

impl Drop for AuthInvoker {
    fn drop(&mut self) {
        unsafe {
            if self.1 {
                mk_auth_invoker_clone_release(self.0);
            }
        }
    }
}

impl From<mk_auth_invoker> for AuthInvoker {
    fn from(value: mk_auth_invoker) -> Self {
        Self(value, false)
    }
}

/// HTTP file-access authentication responder (used by the `on_http_access` event).
#[derive(Debug)]
pub struct HttpAccessPathInvoker(mk_http_access_path_invoker, bool);

impl HttpAccessPathInvoker {
    /// Allows access: `access_path` is the permitted root directory (empty string uses default)
    /// and `cookie_life_second` is the auth cookie lifetime in seconds.
    pub fn allow(&self, access_path: &str, cookie_life_second: i32) {
        let access_path = const_str_to_ptr!(access_path);
        unsafe {
            mk_http_access_path_invoker_do(
                self.0,
                ptr::null(),
                access_path.as_ptr(),
                cookie_life_second,
            )
        }
    }

    /// Denies access with `err_msg`; requests bearing the same cookie skip re-auth for `cookie_life_second`.
    pub fn deny(&self, err_msg: &str, cookie_life_second: i32) {
        let err_msg = const_str_to_ptr!(err_msg);
        unsafe {
            mk_http_access_path_invoker_do(
                self.0,
                err_msg.as_ptr(),
                ptr::null(),
                cookie_life_second,
            )
        }
    }
}

impl Clone for HttpAccessPathInvoker {
    fn clone(&self) -> Self {
        Self(unsafe { mk_http_access_path_invoker_clone(self.0) }, true)
    }
}

impl Drop for HttpAccessPathInvoker {
    fn drop(&mut self) {
        unsafe {
            if self.1 {
                mk_http_access_path_invoker_clone_release(self.0);
            }
        }
    }
}

impl From<mk_http_access_path_invoker> for HttpAccessPathInvoker {
    fn from(value: mk_http_access_path_invoker) -> Self {
        Self(value, false)
    }
}

#[derive(Debug)]
pub struct Parser(mk_parser);

impl Parser {
    pub(crate) fn inner(&self) -> mk_parser {
        self.0
    }

    pub fn method(&self) -> String {
        unsafe { const_ptr_to_string!(mk_parser_get_method(self.0)) }
    }

    pub fn url(&self) -> String {
        unsafe { const_ptr_to_string!(mk_parser_get_url(self.0)) }
    }

    pub fn query_str(&self) -> String {
        unsafe { const_ptr_to_string!(mk_parser_get_url_params(self.0)) }
    }

    pub fn query(&self, key: &str) -> String {
        let key = const_str_to_ptr!(key);
        unsafe { const_ptr_to_string!(mk_parser_get_url_param(self.0, key.as_ptr())) }
    }

    pub fn header(&self, key: &str) -> String {
        let key = const_str_to_ptr!(key);
        unsafe { const_ptr_to_string!(mk_parser_get_header(self.0, key.as_ptr())) }
    }

    pub fn protocol(&self) -> String {
        unsafe { const_ptr_to_string!(mk_parser_get_tail(self.0)) }
    }

    pub fn body(&self) -> String {
        unsafe { const_ptr_to_string!(mk_parser_get_content(self.0, null_mut() as *mut _)) }
    }

    pub fn headers(&self) -> HashMap<String, String> {
        let headers = std::rc::Rc::new(RefCell::new(HashMap::new()));

        self.headers_for_each(Box::new({
            let headers_clone = headers.clone();
            move |key, val| {
                headers_clone.borrow_mut().insert(key, val);
            }
        }));

        let tmp = headers.as_ref().borrow().to_owned();
        tmp
    }

    fn headers_for_each(&self, cb: ParserHeadersForEachCallbackFn) {
        unsafe {
            mk_parser_headers_for_each(
                self.0,
                Some(parser_headers_for_each),
                box_to_mut_void_ptr!(cb),
            )
        }
    }
}

type ParserHeadersForEachCallbackFn = Box<dyn Fn(String, String) + 'static>;
extern "C" fn parser_headers_for_each(
    user_data: *mut ::std::os::raw::c_void,
    key: *const ::std::os::raw::c_char,
    val: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &ParserHeadersForEachCallbackFn = std::mem::transmute(user_data);
        let key = const_ptr_to_string!(key);
        let val = const_ptr_to_string!(val);
        cb(key, val);
    });
}

impl From<mk_parser> for Parser {
    fn from(value: mk_parser) -> Self {
        Parser(value)
    }
}

pub enum CodecId {
    // 0
    H264,
    // 1
    H265,
    // 2
    AAC,
    // 3
    G711A,
    // 4
    G711U,
    // 5
    Opus,
    // 6
    L16,
    // 7
    VP8,
    // 8
    VP9,
    // 9
    AV1,
    // 10
    JPEG,
}

/// i do not why
/// in msvc, 0 is H264, 1 is H265
/// unsafe { MKCodecH264 } will build error with:
///     error LNK2019: unresolved external symbol MKCodecH264
///     error LNK2019: unresolved external symbol MKCodecH265
#[cfg(target_env = "msvc")]
impl Into<i32> for CodecId {
    fn into(self) -> i32 {
        match self {
            CodecId::H264 => 0,
            CodecId::H265 => 1,
            CodecId::AAC => 2,
            CodecId::G711A => 3,
            CodecId::G711U => 4,
            CodecId::Opus => 5,
            CodecId::L16 => 6,
            CodecId::VP8 => 7,
            CodecId::VP9 => 8,
            CodecId::AV1 => 9,
            CodecId::JPEG => 10,
        }
    }
}

#[cfg(not(target_env = "msvc"))]
impl Into<i32> for CodecId {
    fn into(self) -> i32 {
        match self {
            CodecId::H264 => unsafe { MKCodecH264 },
            CodecId::H265 => unsafe { MKCodecH265 },
            CodecId::VP8 => unsafe { MKCodecVP8 },
            CodecId::VP9 => unsafe { MKCodecVP9 },
            CodecId::AV1 => unsafe { MKCodecAV1 },
            CodecId::JPEG => unsafe { MKCodecJPEG },
            CodecId::AAC => unsafe { MKCodecAAC },
            CodecId::G711A => unsafe { MKCodecG711A },
            CodecId::G711U => unsafe { MKCodecG711U },
            CodecId::Opus => unsafe { MKCodecOpus },
            CodecId::L16 => unsafe { MKCodecL16 },
        }
    }
}

#[derive(Debug)]
pub struct RecordInfo(mk_record_info);

impl From<mk_record_info> for RecordInfo {
    fn from(value: mk_record_info) -> Self {
        RecordInfo(value)
    }
}

impl RecordInfo {
    pub fn start_time(&self) -> u64 {
        unsafe { mk_record_info_get_start_time(self.0) }
    }

    pub fn duration(&self) -> f32 {
        unsafe { mk_record_info_get_time_len(self.0) }
    }

    pub fn file_size(&self) -> usize {
        unsafe { mk_record_info_get_file_size(self.0) }
    }

    pub fn file_name(&self) -> String {
        unsafe { const_ptr_to_string!(mk_record_info_get_file_name(self.0)) }
    }

    pub fn file_path(&self) -> String {
        unsafe { const_ptr_to_string!(mk_record_info_get_file_path(self.0)) }
    }

    pub fn folder(&self) -> String {
        unsafe { const_ptr_to_string!(mk_record_info_get_folder(self.0)) }
    }

    pub fn app(&self) -> String {
        unsafe { const_ptr_to_string!(mk_record_info_get_app(self.0)) }
    }

    pub fn stream(&self) -> String {
        unsafe { const_ptr_to_string!(mk_record_info_get_stream(self.0)) }
    }

    pub fn vhost(&self) -> String {
        unsafe { const_ptr_to_string!(mk_record_info_get_vhost(self.0)) }
    }

    pub fn url(&self) -> String {
        unsafe { const_ptr_to_string!(mk_record_info_get_url(self.0)) }
    }
}

pub struct RtcTransport(mk_rtc_transport);

impl From<mk_rtc_transport> for RtcTransport {
    fn from(value: mk_rtc_transport) -> Self {
        RtcTransport(value)
    }
}

impl RtcTransport {
    pub fn send_datachannel(&self, data: &[u8], sid: u16, ppid: u32) {
        unsafe {
            mk_rtc_send_datachannel(
                self.0,
                sid,
                ppid,
                data.as_ptr() as *const c_char,
                data.len(),
            )
        }
    }
}

#[allow(dead_code)]
pub(crate) extern "C" fn on_user_data_free(_user_data: *mut std::os::raw::c_void) {
    // do nothing
}

/// Reference-counted ZLMediaKit buffer (`mk_buffer`). `Clone` increments refcount; `Drop` decrements.
pub struct Buffer(mk_buffer);

impl Buffer {
    /// Copies `data` into a newly allocated ZLMediaKit buffer.
    pub fn from_slice(data: &[u8]) -> Self {
        // When `len == 0`, ZLMediaKit's `mk_buffer_from_char` calls `strlen(data)`;
        // pass a NUL-terminated static byte so empty slices never read out of bounds.
        let (ptr, len) = if data.is_empty() {
            (c"".as_ptr(), 0)
        } else {
            (data.as_ptr() as *const c_char, data.len())
        };
        Self(unsafe { mk_buffer_from_char(ptr, len, None, null_mut()) })
    }

    /// Zero-copy constructor: drops the `Arc` when ZLMediaKit releases the buffer.
    pub fn from_arc(data: std::sync::Arc<[u8]>) -> Self {
        if data.is_empty() {
            return Self::from_slice(&[]);
        }
        unsafe extern "C" fn release_arc(
            user_data: *mut ::std::os::raw::c_void,
            _data: *mut ::std::os::raw::c_void,
        ) {
            crate::ffi_guard(|| {
                if !user_data.is_null() {
                    unsafe {
                        let _ = Box::from_raw(user_data as *mut std::sync::Arc<[u8]>);
                    }
                }
            });
        }

        let ptr = data.as_ptr() as *const c_char;
        let len = data.len();
        let user_data = Box::into_raw(Box::new(data)) as *mut ::std::os::raw::c_void;
        Self(unsafe { mk_buffer_from_char(ptr, len, Some(release_arc), user_data) })
    }

    pub fn data(&self) -> &[u8] {
        unsafe {
            let p = mk_buffer_get_data(self.0);
            let n = mk_buffer_get_size(self.0);
            if p.is_null() || n == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(p as *const u8, n)
            }
        }
    }

    pub fn len(&self) -> usize {
        unsafe { mk_buffer_get_size(self.0) }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Constructs a `Buffer` from a raw C callback argument (increments refcount; decrements on Drop).
    ///
    /// # Safety
    /// `ptr` must be a valid `mk_buffer` that stays alive for this call. When C passes the
    /// address of a stack-allocated `shared_ptr` (e.g. `FrameMerger` or `TcpSession` data
    /// callbacks), this must be called synchronously inside the callback stack frame.
    pub(crate) unsafe fn from_raw_ref(ptr: mk_buffer) -> Self {
        Self(mk_buffer_ref(ptr))
    }

    pub(crate) fn inner(&self) -> mk_buffer {
        self.0
    }
}

impl Clone for Buffer {
    fn clone(&self) -> Self {
        Self(unsafe { mk_buffer_ref(self.0) })
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe { mk_buffer_unref(self.0) }
    }
}

// Reference-counted immutable buffer: data is read-only and ref/unref are atomic.
unsafe impl Send for Buffer {}
unsafe impl Sync for Buffer {}

/// HTTP payload body used by [`crate::event::HttpResponseInvoker`] and
/// [`crate::httpclient::HttpRequester`].
pub struct HttpBody(mk_http_body);

impl HttpBody {
    pub fn from_string(body: &str) -> Self {
        let len = body.len();
        let body = const_str_to_ptr!(body);
        Self(unsafe { mk_http_body_from_string(body.as_ptr(), len) })
    }

    pub fn from_buffer(buffer: &Buffer) -> Self {
        Self(unsafe { mk_http_body_from_buffer(buffer.inner()) })
    }

    pub fn from_file(file_path: &str) -> Self {
        let file_path = const_str_to_ptr!(file_path);
        Self(unsafe { mk_http_body_from_file(file_path.as_ptr()) })
    }

    /// Builds a `multipart/form-data` body from `(key, value)` form fields and a file path.
    pub fn from_multi_form(fields: &[(&str, &str)], file_path: &str) -> Self {
        let mut cstrs = Vec::with_capacity(fields.len() * 2);
        for (k, v) in fields {
            cstrs.push(const_str_to_ptr!(*k));
            cstrs.push(const_str_to_ptr!(*v));
        }
        let mut ptrs: Vec<*const c_char> = cstrs.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        let file_path = const_str_to_ptr!(file_path);
        Self(unsafe { mk_http_body_from_multi_form(ptrs.as_mut_ptr(), file_path.as_ptr()) })
    }

    pub(crate) fn inner(&self) -> mk_http_body {
        self.0
    }
}

impl Drop for HttpBody {
    fn drop(&mut self) {
        unsafe { mk_http_body_release(self.0) }
    }
}

// Wraps a shared_ptr and exposes no shared mutable state, so `Send` alone suffices.
unsafe impl Send for HttpBody {}
