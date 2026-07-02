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
    /// 以 ini（ProtocolOption 细粒度协议配置：enable_rtsp/enable_rtmp/enable_hls/
    /// enable_mp4/mp4_save_path 等）创建媒体源；比 [`Media::new`] 的两个开关更全。
    pub fn new_with_ini(vhost: &str, app: &str, stream: &str, duration: f32, ini: &EnvIni) -> Self {
        let vhost = const_str_to_ptr!(vhost);
        let app = const_str_to_ptr!(app);
        let stream = const_str_to_ptr!(stream);
        unsafe {
            mk_media_create2(
                vhost.as_ptr(),
                app.as_ptr(),
                stream.as_ptr(),
                duration,
                *ini.as_ref(),
            )
        }
        .into()
    }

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

    /// Feeds one encoded frame (video or audio) into the media source.
    ///
    /// Returns `true` if the frame was accepted.
    pub fn input_frame(&self, frame: &Frame) -> bool {
        unsafe { mk_media_input_frame(self.0, frame.as_c_ptr()) == 1 }
    }

    /// 输入单帧 H264（可含 00 00 00 01 前缀），时间戳毫秒。
    pub fn input_h264(&self, data: &[u8], dts: u64, pts: u64) -> bool {
        unsafe {
            mk_media_input_h264(
                self.0,
                data.as_ptr() as *const ::std::os::raw::c_void,
                data.len() as i32,
                dts,
                pts,
            ) == 1
        }
    }

    /// 输入单帧 H265（可含 00 00 00 01 前缀），时间戳毫秒。
    pub fn input_h265(&self, data: &[u8], dts: u64, pts: u64) -> bool {
        unsafe {
            mk_media_input_h265(
                self.0,
                data.as_ptr() as *const ::std::os::raw::c_void,
                data.len() as i32,
                dts,
                pts,
            ) == 1
        }
    }

    /// 输入单帧 AAC：`data` 不含 adts 头；`adts` 为 7 字节 adts 头，可为 None。
    pub fn input_aac(&self, data: &[u8], dts: u64, adts: Option<&[u8; 7]>) -> bool {
        unsafe {
            mk_media_input_aac(
                self.0,
                data.as_ptr() as *const ::std::os::raw::c_void,
                data.len() as i32,
                dts,
                adts.map_or(std::ptr::null_mut(), |a| {
                    a.as_ptr() as *mut ::std::os::raw::c_void
                }),
            ) == 1
        }
    }

    /// 输入单帧 PCM 音频（需 init_audio 后使用），时间戳毫秒。
    pub fn input_pcm(&self, data: &[u8], pts: u64) -> bool {
        unsafe {
            mk_media_input_pcm(
                self.0,
                data.as_ptr() as *mut ::std::os::raw::c_void,
                data.len() as i32,
                pts,
            ) == 1
        }
    }

    /// 输入单帧 OPUS/G711 等音频帧，时间戳毫秒。
    pub fn input_audio(&self, data: &[u8], dts: u64) -> bool {
        unsafe {
            mk_media_input_audio(
                self.0,
                data.as_ptr() as *const ::std::os::raw::c_void,
                data.len() as i32,
                dts,
            ) == 1
        }
    }

    /// 输入 yuv420p 视频帧；`planes`/`linesize` 为 Y/U/V 三平面，`cts` 为采集时间戳毫秒。
    ///
    /// # Safety
    /// C 侧按 `linesize` 与 init_video 配置的高度读取各平面（Y 平面
    /// `linesize[0] × height`、U/V 平面 `linesize[1|2] × height/2` 字节），
    /// 调用方必须保证每个平面切片至少有这么多数据，否则越界读。
    pub unsafe fn input_yuv(&self, planes: [&[u8]; 3], linesize: [i32; 3], cts: u64) {
        let mut ptrs: [*const ::std::os::raw::c_char; 3] = [
            planes[0].as_ptr() as *const ::std::os::raw::c_char,
            planes[1].as_ptr() as *const ::std::os::raw::c_char,
            planes[2].as_ptr() as *const ::std::os::raw::c_char,
        ];
        let mut linesize = linesize;
        unsafe { mk_media_input_yuv(self.0, ptrs.as_mut_ptr(), linesize.as_mut_ptr(), cts) }
    }

    /// 观看总人数（含所有 schema）。
    pub fn total_reader_count(&self) -> i32 {
        unsafe { mk_media_total_reader_count(self.0) }
    }

    /// MediaSource.close() 请求关闭本流时触发；收到后应释放本对象及相关资源，
    /// 否则关闭操作无效。
    pub fn on_close<T>(&self, cb: T)
    where
        T: FnMut() + Send + Sync + 'static,
    {
        let cb: OnMediaCloseCallbackFn = Box::new(cb);
        unsafe {
            mk_media_set_on_close2(
                self.0,
                Some(on_media_close),
                box_to_mut_void_ptr!(cb),
                Some(free_media_close_cb),
            )
        }
    }

    /// 播放器 seek 请求（毫秒）；返回 true 表示接受并处理该请求，false 忽略。
    pub fn on_seek<T>(&self, cb: T)
    where
        T: FnMut(u32) -> bool + Send + Sync + 'static,
    {
        let cb: OnMediaSeekCallbackFn = Box::new(cb);
        unsafe {
            mk_media_set_on_seek2(
                self.0,
                Some(on_media_seek),
                box_to_mut_void_ptr!(cb),
                Some(free_media_seek_cb),
            )
        }
    }

    /// 播放器暂停/恢复请求（true=暂停）；返回 true 表示接受该请求。
    pub fn on_pause<T>(&self, cb: T)
    where
        T: FnMut(bool) -> bool + Send + Sync + 'static,
    {
        let cb: OnMediaPauseCallbackFn = Box::new(cb);
        unsafe {
            mk_media_set_on_pause2(
                self.0,
                Some(on_media_pause),
                box_to_mut_void_ptr!(cb),
                Some(free_media_pause_cb),
            )
        }
    }

    /// 播放器倍速请求（0.5/1.0/2.0…）；返回 true 表示接受该请求。
    pub fn on_speed<T>(&self, cb: T)
    where
        T: FnMut(f32) -> bool + Send + Sync + 'static,
    {
        let cb: OnMediaSpeedCallbackFn = Box::new(cb);
        unsafe {
            mk_media_set_on_speed2(
                self.0,
                Some(on_media_speed),
                box_to_mut_void_ptr!(cb),
                Some(free_media_speed_cb),
            )
        }
    }

    /// 本媒体的某 schema 源注册/注销时触发；`regist` true=注册。
    /// `MediaSource` 引用仅在回调栈内有效。
    pub fn on_regist<T>(&self, cb: T)
    where
        T: FnMut(&crate::obj::MediaSource, bool) + Send + Sync + 'static,
    {
        let cb: OnMediaRegistCallbackFn = Box::new(cb);
        unsafe {
            mk_media_set_on_regist2(
                self.0,
                Some(on_media_regist),
                box_to_mut_void_ptr!(cb),
                Some(free_media_regist_cb),
            )
        }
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

crate::free_boxed_cb!(pub(crate) free_send_rtp_result_cb, OnSendRtpResultCallbackFn);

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

type OnMediaCloseCallbackFn = Box<dyn FnMut() + Send + Sync + 'static>;
crate::free_boxed_cb!(free_media_close_cb, OnMediaCloseCallbackFn);

extern "C" fn on_media_close(user_data: *mut ::std::os::raw::c_void) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnMediaCloseCallbackFn = std::mem::transmute(user_data);
        cb();
    });
}

type OnMediaSeekCallbackFn = Box<dyn FnMut(u32) -> bool + Send + Sync + 'static>;
crate::free_boxed_cb!(free_media_seek_cb, OnMediaSeekCallbackFn);

extern "C" fn on_media_seek(
    user_data: *mut ::std::os::raw::c_void,
    stamp_ms: u32,
) -> ::std::os::raw::c_int {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnMediaSeekCallbackFn = std::mem::transmute(user_data);
        cb(stamp_ms) as ::std::os::raw::c_int
    })
}

type OnMediaPauseCallbackFn = Box<dyn FnMut(bool) -> bool + Send + Sync + 'static>;
crate::free_boxed_cb!(free_media_pause_cb, OnMediaPauseCallbackFn);

extern "C" fn on_media_pause(
    user_data: *mut ::std::os::raw::c_void,
    pause: ::std::os::raw::c_int,
) -> ::std::os::raw::c_int {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnMediaPauseCallbackFn = std::mem::transmute(user_data);
        cb(pause != 0) as ::std::os::raw::c_int
    })
}

type OnMediaSpeedCallbackFn = Box<dyn FnMut(f32) -> bool + Send + Sync + 'static>;
crate::free_boxed_cb!(free_media_speed_cb, OnMediaSpeedCallbackFn);

extern "C" fn on_media_speed(
    user_data: *mut ::std::os::raw::c_void,
    speed: f32,
) -> ::std::os::raw::c_int {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnMediaSpeedCallbackFn = std::mem::transmute(user_data);
        cb(speed) as ::std::os::raw::c_int
    })
}

type OnMediaRegistCallbackFn =
    Box<dyn FnMut(&crate::obj::MediaSource, bool) + Send + Sync + 'static>;
crate::free_boxed_cb!(free_media_regist_cb, OnMediaRegistCallbackFn);

extern "C" fn on_media_regist(
    user_data: *mut ::std::os::raw::c_void,
    sender: mk_media_source,
    regist: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnMediaRegistCallbackFn = std::mem::transmute(user_data);
        let source = crate::obj::MediaSource::from(sender);
        cb(&source, regist != 0);
    });
}
