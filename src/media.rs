use rszlm_sys::*;

use crate::{
    box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr,
    frame::Frame,
    init::EnvIni,
    obj::{CodecId, Track},
    DEFAULT_VHOST,
};

/// startSendRtp 的连接类型。
///
/// 对应 mk_media.h `con_type`：0 tcp主动 / 1 udp主动 / 2 tcp被动 / 3 udp被动。
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtpSendConType {
    TcpActive = 0,
    UdpActive = 1,
    TcpPassive = 2,
    UdpPassive = 3,
}

/// A media source/sender that pushes frames into ZLMediaKit for publishing.
///
/// Create a `Media` with [`Media::new`], configure video/audio with [`init_video`](Media::init_video)
/// and [`init_audio`](Media::init_audio) (or [`init_track`](Media::init_track)), then call
/// [`init_complete`](Media::init_complete) and feed frames via [`input_frame`](Media::input_frame).
///
/// # Example
///
/// ```ignore
/// let media = Media::new(
///     None,
///     "live",
///     "stream1",
///     0.0,
///     true,
///     false,
/// );
/// media.init_video(CodecId::H264, 1280, 720, 25.0, 1_000_000);
/// media.init_complete();
/// media.input_frame(&frame);
/// ```
pub struct Media(mk_media);

impl Media {
    /// Creates a new media source.
    ///
    /// # Arguments
    ///
    /// * `vhost` - Virtual host name; `None` for default.
    /// * `app` - Application name (e.g. `"live"`).
    /// * `stream` - Stream ID.
    /// * `duration` - Duration in seconds; if live, set to 0.0.
    /// * `hls_enabled` - Whether to enable HLS output.
    /// * `mp4_enabled` - Whether to enable MP4 recording.
    pub fn new(
        vhost: &str,
        app: &str,
        stream: &str,
        duration: f32,
        hls_enabled: bool,
        mp4_enabled: bool,
    ) -> Self {
        let vhost = const_str_to_ptr!(vhost);
        let app = const_str_to_ptr!(app);
        let stream = const_str_to_ptr!(stream);
        unsafe {
            mk_media_create(
                vhost.as_ptr(),
                app.as_ptr(),
                stream.as_ptr(),
                duration,
                hls_enabled as i32,
                mp4_enabled as i32,
            )
        }
        .into()
    }

    /// Creates a new media source.
    ///
    /// # Arguments
    ///
    /// * `vhost` - default vhost `__defaultVhost__`
    /// * `app` - Application name (e.g. `"live"`).
    /// * `stream` - Stream ID.
    /// * `duration` - Duration in seconds; if live, set to 0.0.
    /// * `hls_enabled` - Whether to enable HLS output.
    /// * `mp4_enabled` - Whether to enable MP4 recording.
    pub fn new_with_default_vhost(
        app: &str,
        stream: &str,
        duration: f32,
        hls_enabled: bool,
        mp4_enabled: bool,
    ) -> Self {
        Self::new(
            DEFAULT_VHOST,
            app,
            stream,
            duration,
            hls_enabled,
            mp4_enabled,
        )
    }

    /// Initializes a track from an existing [`Track`] (e.g. parsed from SDP or another source).
    pub fn init_track(&self, track: &Track) {
        unsafe { mk_media_init_track(self.0, track.inner()) }
    }

    /// Initializes the video track.
    ///
    /// Returns `true` on success. Call this before pushing video frames.
    ///
    /// # Arguments
    ///
    /// * `codec_id` - Video codec (e.g. H264, H265).
    /// * `width` - Frame width in pixels.
    /// * `height` - Frame height in pixels.
    /// * `fps` - Frames per second.
    /// * `bit_rate` - Bitrate in bits per second.
    pub fn init_video(
        &self,
        codec_id: CodecId,
        width: i32,
        height: i32,
        fps: f32,
        bit_rate: i32,
    ) -> bool {
        unsafe { mk_media_init_video(self.0, codec_id.into(), width, height, fps, bit_rate) == 1 }
    }

    /// Initializes the audio track.
    ///
    /// Returns `true` on success. Call this before pushing audio frames.
    ///
    /// # Arguments
    ///
    /// * `codec_id` - Audio codec (e.g. AAC).
    /// * `sample_rate` - Sample rate in Hz.
    /// * `channels` - Number of channels.
    /// * `bit_rate` - Bitrate in bits per second.
    pub fn init_audio(
        &self,
        codec_id: CodecId,
        sample_rate: i32,
        channels: i32,
        bit_rate: i32,
    ) -> bool {
        unsafe {
            mk_media_init_audio(self.0, codec_id.into(), sample_rate, channels, bit_rate) == 1
        }
    }

    /// Marks track setup as complete.
    ///
    /// Call this after all video/audio tracks are initialized (e.g. after `init_video` and/or
    /// `init_audio`). For single-track streams, ZLMediaKit otherwise waits ~3 seconds to see if
    /// more tracks will be added; calling this avoids that delay.
    pub fn init_complete(&self) {
        unsafe { mk_media_init_complete(self.0) }
    }

    /// Feeds one encoded frame (video or audio) into the media source.
    ///
    /// Returns `true` if the frame was accepted.
    /// 开始把本路流以 ps-rtp 发往 `dst_url:dst_port`（GB28181 级联/向上级平台发流）。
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
                Some(ini) => mk_media_start_send_rtp4(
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
                None => mk_media_start_send_rtp2(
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

    /// 停止 ps-rtp 发送；`ssrc` 为 None（或空串）时停止本路媒体的全部 rtp 发送。线程安全。
    pub fn stop_send_rtp(&self, ssrc: Option<&str>) {
        match ssrc {
            Some(s) => {
                let s = const_str_to_ptr!(s);
                unsafe { mk_media_stop_send_rtp(self.0, s.as_ptr()) }
            }
            None => unsafe { mk_media_stop_send_rtp(self.0, std::ptr::null()) },
        }
    }

    pub fn input_frame(&self, frame: &Frame) -> bool {
        unsafe { mk_media_input_frame(self.0, frame.as_c_ptr()) == 1 }
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        unsafe { mk_media_release(self.0) }
    }
}

impl From<mk_media> for Media {
    fn from(sender: mk_media) -> Self {
        Media(sender)
    }
}

unsafe impl Send for Media {}
unsafe impl Sync for Media {}

/// startSendRtp 结果回调：`(local_port, err, msg)`，err == 0 为成功。
/// ZLM 首次回调后内部会持续重试，回调只报告首次结果。
pub(crate) type OnSendRtpResultCallbackFn = Box<dyn FnMut(u16, i32, String) + Send + Sync + 'static>;

/// Frees the boxed send-rtp result callback when ZLMediaKit's shared_ptr deleter fires.
pub(crate) extern "C" fn free_send_rtp_result_cb(user_data: *mut ::std::os::raw::c_void) {
    crate::ffi_guard(|| {
        if !user_data.is_null() {
            unsafe {
                let _ = Box::from_raw(user_data as *mut OnSendRtpResultCallbackFn);
            }
        }
    });
}

pub(crate) extern "C" fn on_send_rtp_result(
    user_data: *mut ::std::os::raw::c_void,
    local_port: u16,
    err: ::std::os::raw::c_int,
    msg: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnSendRtpResultCallbackFn = std::mem::transmute(user_data);
        cb(local_port, err, const_ptr_to_string!(msg));
    });
}
