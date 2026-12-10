use rszlm_sys::*;

use crate::{
    box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr,
    frame::Frame,
    init::EnvIni,
    obj::{CodecId, Track},
    DEFAULT_VHOST,
};

/// Connection mode for `start_send_rtp`.
///
/// Maps to `con_type` in `mk_media.h`: 0 TCP active / 1 UDP active / 2 TCP passive / 3 UDP passive.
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

    /// Creates a new media source using an `EnvIni` (`ProtocolOption` fields such as
    /// `enable_rtsp`/`enable_rtmp`/`enable_hls`/`enable_mp4`/`mp4_save_path`, etc.),
    /// offering finer-grained control than the two boolean flags on [`Media::new`].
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

    /// Starts sending this stream as PS-RTP to `dst_url:dst_port` (e.g. GB28181 cascade forwarding).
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

    /// Stops PS-RTP sending; passing `None` (or an empty string) stops all RTP senders for this media. Thread-safe.
    pub fn stop_send_rtp(&self, ssrc: Option<&str>) {
        match ssrc {
            Some(s) => {
                let s = const_str_to_ptr!(s);
                unsafe { mk_media_stop_send_rtp(self.0, s.as_ptr()) }
            }
            None => unsafe { mk_media_stop_send_rtp(self.0, std::ptr::null()) },
        }
    }

    /// Returns the event thread that owns this media source.
    pub fn owner_thread(&self) -> crate::thread::EventThread<'_> {
        unsafe { crate::thread::EventThread::from_raw(mk_media_get_owner_thread(self.0)) }
    }

    /// Feeds one encoded frame (video or audio) into the media source.
    ///
    /// Returns `true` if the frame was accepted.
    pub fn input_frame(&self, frame: &Frame) -> bool {
        unsafe { mk_media_input_frame(self.0, frame.as_c_ptr()) == 1 }
    }

    /// Feeds a single H264 frame (optionally with `00 00 00 01` prefix); timestamps are in milliseconds.
    pub fn input_h264(&self, data: &[u8], dts: u64, pts: u64) -> bool {
        if data.is_empty() {
            return false;
        }
        let Ok(len) = i32::try_from(data.len()) else {
            return false;
        };
        unsafe {
            mk_media_input_h264(
                self.0,
                data.as_ptr() as *const ::std::os::raw::c_void,
                len,
                dts,
                pts,
            ) == 1
        }
    }

    /// Feeds a single H265 frame (optionally with `00 00 00 01` prefix); timestamps are in milliseconds.
    pub fn input_h265(&self, data: &[u8], dts: u64, pts: u64) -> bool {
        if data.is_empty() {
            return false;
        }
        let Ok(len) = i32::try_from(data.len()) else {
            return false;
        };
        unsafe {
            mk_media_input_h265(
                self.0,
                data.as_ptr() as *const ::std::os::raw::c_void,
                len,
                dts,
                pts,
            ) == 1
        }
    }

    /// Feeds a single AAC frame: `data` omits the ADTS header, and `adts` is an optional 7-byte ADTS header.
    pub fn input_aac(&self, data: &[u8], dts: u64, adts: Option<&[u8; 7]>) -> bool {
        if data.is_empty() {
            return false;
        }
        let Ok(len) = i32::try_from(data.len()) else {
            return false;
        };
        unsafe {
            mk_media_input_aac(
                self.0,
                data.as_ptr() as *const ::std::os::raw::c_void,
                len,
                dts,
                adts.map_or(std::ptr::null_mut(), |a| {
                    a.as_ptr() as *mut ::std::os::raw::c_void
                }),
            ) == 1
        }
    }

    /// Feeds a single PCM audio frame (requires prior `init_audio`); timestamp is in milliseconds.
    pub fn input_pcm(&self, data: &[u8], pts: u64) -> bool {
        if data.is_empty() {
            return false;
        }
        let Ok(len) = i32::try_from(data.len()) else {
            return false;
        };
        unsafe {
            mk_media_input_pcm(
                self.0,
                data.as_ptr() as *mut ::std::os::raw::c_void,
                len,
                pts,
            ) == 1
        }
    }

    /// Feeds a single OPUS/G711/etc. audio frame; timestamp is in milliseconds.
    pub fn input_audio(&self, data: &[u8], dts: u64) -> bool {
        if data.is_empty() {
            return false;
        }
        let Ok(len) = i32::try_from(data.len()) else {
            return false;
        };
        unsafe {
            mk_media_input_audio(
                self.0,
                data.as_ptr() as *const ::std::os::raw::c_void,
                len,
                dts,
            ) == 1
        }
    }

    /// Feeds a YUV420p video frame; `planes`/`linesize` are the Y/U/V planes and `cts` is the capture timestamp in ms.
    ///
    /// # Safety
    /// C reads each plane according to `linesize` and the height configured in `init_video`
    /// (`linesize[0] * height` bytes for Y, `linesize[1|2] * height / 2` bytes for U/V);
    /// callers must ensure each plane slice is at least that large to avoid out-of-bounds reads.
    pub unsafe fn input_yuv(&self, planes: [&[u8]; 3], linesize: [i32; 3], cts: u64) {
        let mut ptrs: [*const ::std::os::raw::c_char; 3] = [
            planes[0].as_ptr() as *const ::std::os::raw::c_char,
            planes[1].as_ptr() as *const ::std::os::raw::c_char,
            planes[2].as_ptr() as *const ::std::os::raw::c_char,
        ];
        let mut linesize = linesize;
        unsafe { mk_media_input_yuv(self.0, ptrs.as_mut_ptr(), linesize.as_mut_ptr(), cts) }
    }

    /// Total viewer count across all schemas.
    pub fn total_reader_count(&self) -> i32 {
        unsafe { mk_media_total_reader_count(self.0) }
    }

    /// Fires when `MediaSource.close()` requests closing this stream; the callback should
    /// release this `Media` and associated resources, otherwise the close has no effect.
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

    /// Player seek request (in milliseconds); return `true` to accept and handle, `false` to ignore.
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

    /// Player pause/resume request (`true` = pause); return `true` to accept.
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

    /// Player playback speed request (e.g. 0.5, 1.0, 2.0); return `true` to accept.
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

    /// Fires when a schema source for this media registers or unregisters (`regist`: `true` = registered).
    /// The `MediaSource` reference is only valid for the duration of the callback.
    pub fn on_regist<T>(&self, cb: T)
    where
        T: FnMut(&crate::obj::MediaSource<'_>, bool) + Send + Sync + 'static,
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

/// `startSendRtp` result callback: `(local_port, err, msg)` where `err == 0` indicates success.
/// ZLMediaKit keeps retrying after the first callback, so only the initial result is reported.
pub(crate) type OnSendRtpResultCallbackFn =
    Box<dyn FnMut(u16, i32, String) + Send + Sync + 'static>;

crate::free_boxed_cb!(pub(crate) free_send_rtp_result_cb, OnSendRtpResultCallbackFn);

pub(crate) extern "C" fn on_send_rtp_result(
    user_data: *mut ::std::os::raw::c_void,
    local_port: u16,
    err: ::std::os::raw::c_int,
    msg: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnSendRtpResultCallbackFn =
            &mut *(user_data as *mut OnSendRtpResultCallbackFn);
        cb(local_port, err, const_ptr_to_string!(msg));
    });
}

type OnMediaCloseCallbackFn = Box<dyn FnMut() + Send + Sync + 'static>;
crate::free_boxed_cb!(free_media_close_cb, OnMediaCloseCallbackFn);

extern "C" fn on_media_close(user_data: *mut ::std::os::raw::c_void) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnMediaCloseCallbackFn = &mut *(user_data as *mut OnMediaCloseCallbackFn);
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
        let cb: &mut OnMediaSeekCallbackFn = &mut *(user_data as *mut OnMediaSeekCallbackFn);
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
        let cb: &mut OnMediaPauseCallbackFn = &mut *(user_data as *mut OnMediaPauseCallbackFn);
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
        let cb: &mut OnMediaSpeedCallbackFn = &mut *(user_data as *mut OnMediaSpeedCallbackFn);
        cb(speed) as ::std::os::raw::c_int
    })
}

type OnMediaRegistCallbackFn =
    Box<dyn FnMut(&crate::obj::MediaSource<'_>, bool) + Send + Sync + 'static>;
crate::free_boxed_cb!(free_media_regist_cb, OnMediaRegistCallbackFn);

extern "C" fn on_media_regist(
    user_data: *mut ::std::os::raw::c_void,
    sender: mk_media_source,
    regist: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnMediaRegistCallbackFn = &mut *(user_data as *mut OnMediaRegistCallbackFn);
        let source = crate::obj::MediaSource::from_raw(sender);
        cb(&source, regist != 0);
    });
}
