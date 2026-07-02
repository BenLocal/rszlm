use std::{
    cell::RefCell,
    collections::HashMap,
    os::raw::c_char,
    ptr::{self, null_mut},
};

use rszlm_sys::*;

use crate::{
    box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr,
    init::EnvIni,
    media::{free_send_rtp_result_cb, on_send_rtp_result, OnSendRtpResultCallbackFn, RtpSendConType},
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

    /// 开始把本源以 ps-rtp 发往 `dst_url:dst_port`（对已注册流做 GB28181 级联转发）。
    ///
    /// `ssrc` 为十进制字符串；`options` 传 None 用 ZLM 默认参数。线程安全。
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

    /// 停止本源的全部 ps-rtp 发送。返回 ZLM 是否执行成功。线程安全。
    pub fn stop_send_rtp(&self) -> bool {
        unsafe { mk_media_source_stop_send_rtp(self.0) != 0 }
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

    pub(crate) fn inner(&self) -> mk_track {
        self.0
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        unsafe { mk_track_unref(self.0) }
    }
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

#[derive(Debug)]
pub struct Parser(mk_parser);

impl Parser {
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
