//! PS/TS muxer (`mk_mpeg_muxer`) and PS demuxer (`mk_ps_decoder`):
//! - [`MpegMuxer`] muxes [`Frame`]s into a PS or TS byte stream via callback (e.g. custom GB28181 PS transport).
//! - [`PsDecoder`] demuxes an incoming MPEG-PS byte stream into elementary stream metadata and frames.

use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, frame::Frame, obj::Track};

/// Muxer output callback: `(data, timestamp_ms, key_pos)`. `key_pos` is `true` when
/// this chunk begins at a keyframe (usable as a segment or packetization boundary).
type OnMpegMuxerFrameCallbackFn = Box<dyn FnMut(&[u8], u64, bool) + Send + Sync + 'static>;

extern "C" fn on_mpeg_muxer_frame(
    user_data: *mut ::std::os::raw::c_void,
    _muxer: mk_mpeg_muxer,
    frame: *const ::std::os::raw::c_char,
    size: usize,
    timestamp: u64,
    key_pos: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        if frame.is_null() || size == 0 {
            return;
        }
        let cb: &mut OnMpegMuxerFrameCallbackFn =
            &mut *(user_data as *mut OnMpegMuxerFrameCallbackFn);
        let data = std::slice::from_raw_parts(frame as *const u8, size);
        cb(data, timestamp, key_pos != 0);
    });
}

/// PS/TS muxer. Usage: `new` -> [`init_track`](MpegMuxer::init_track) ->
/// [`init_complete`](MpegMuxer::init_complete) -> repeated [`input_frame`](MpegMuxer::input_frame).
pub struct MpegMuxer {
    ctx: mk_mpeg_muxer,
    user_data: *mut ::std::os::raw::c_void,
}

impl MpegMuxer {
    /// Creates a muxer: `is_ps = true` outputs PS, `false` outputs TS;
    /// muxed output is delivered to `cb(data, timestamp_ms, key_pos)`.
    pub fn new<T>(is_ps: bool, cb: T) -> Self
    where
        T: FnMut(&[u8], u64, bool) + Send + Sync + 'static,
    {
        Self::new_inner(is_ps, Box::new(cb))
    }

    fn new_inner(is_ps: bool, cb: OnMpegMuxerFrameCallbackFn) -> Self {
        let user_data = box_to_mut_void_ptr!(cb);
        Self {
            ctx: unsafe {
                mk_mpeg_muxer_create(Some(on_mpeg_muxer_frame), user_data, is_ps as i32)
            },
            user_data,
        }
    }

    /// Adds an audio or video track (call before [`init_complete`](MpegMuxer::init_complete)).
    pub fn init_track(&mut self, track: &Track) {
        unsafe { mk_mpeg_muxer_init_track(self.ctx, track.inner() as *mut ::std::os::raw::c_void) }
    }

    /// Signals that all tracks have been added.
    pub fn init_complete(&mut self) {
        unsafe { mk_mpeg_muxer_init_complete(self.ctx) }
    }

    /// Feeds one frame to be muxed.
    pub fn input_frame(&mut self, frame: &Frame) -> bool {
        unsafe { mk_mpeg_muxer_input_frame(self.ctx, frame.as_c_ptr()) == 1 }
    }
}

impl Drop for MpegMuxer {
    fn drop(&mut self) {
        unsafe {
            mk_mpeg_muxer_release(self.ctx);
            if !self.user_data.is_null() {
                // reclaim the boxed callback leaked into `user_data`
                let _ = Box::from_raw(self.user_data as *mut OnMpegMuxerFrameCallbackFn);
            }
        }
    }
}

// The inner C object can be moved across threads, but `input_frame` has no internal
// synchronization and cannot be called concurrently, so implement `Send` without `Sync`.
unsafe impl Send for MpegMuxer {}

type OnPsStreamCallbackFn = Box<dyn FnMut(i32, i32, &[u8], bool) + Send + Sync + 'static>;
type OnPsFrameCallbackFn = Box<dyn FnMut(i32, i32, i32, i64, i64, &[u8]) + Send + Sync + 'static>;

struct PsDecoderCallbacks {
    on_stream: Option<OnPsStreamCallbackFn>,
    on_frame: OnPsFrameCallbackFn,
}

extern "C" fn on_ps_decoder_stream(
    user_data: *mut ::std::os::raw::c_void,
    stream: ::std::os::raw::c_int,
    codecid: ::std::os::raw::c_int,
    ext: *const ::std::os::raw::c_void,
    ext_len: usize,
    finish: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        let cbs = &mut *(user_data as *mut PsDecoderCallbacks);
        if let Some(cb) = cbs.on_stream.as_mut() {
            let ext_slice = if ext.is_null() || ext_len == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(ext as *const u8, ext_len)
            };
            cb(stream, codecid, ext_slice, finish != 0);
        }
    });
}

extern "C" fn on_ps_decoder_frame(
    user_data: *mut ::std::os::raw::c_void,
    stream: ::std::os::raw::c_int,
    codecid: ::std::os::raw::c_int,
    flags: ::std::os::raw::c_int,
    pts: i64,
    dts: i64,
    data: *const ::std::os::raw::c_void,
    bytes: usize,
) {
    crate::ffi_guard(|| unsafe {
        let cbs = &mut *(user_data as *mut PsDecoderCallbacks);
        let payload = if data.is_null() || bytes == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(data as *const u8, bytes)
        };
        (cbs.on_frame)(stream, codecid, flags, pts, dts, payload);
    });
}

/// MPEG-PS stream demuxer (`mk_ps_decoder`).
pub struct PsDecoder {
    ctx: mk_ps_decoder,
    user_data: *mut ::std::os::raw::c_void,
}

impl PsDecoder {
    /// Creates a PS decoder with only a frame callback:
    /// `(stream, codec_id, flags, pts, dts, data)`.
    pub fn new<F>(on_frame: F) -> Self
    where
        F: FnMut(i32, i32, i32, i64, i64, &[u8]) + Send + Sync + 'static,
    {
        let cbs = Box::new(PsDecoderCallbacks {
            on_stream: None,
            on_frame: Box::new(on_frame),
        });
        let user_data = Box::into_raw(cbs) as *mut ::std::os::raw::c_void;
        Self {
            ctx: unsafe { mk_ps_decoder_create(None, Some(on_ps_decoder_frame), user_data) },
            user_data,
        }
    }

    /// Creates a PS decoder with both a stream-discovery callback
    /// `(stream, codec_id, extra, finish)` and a frame callback
    /// `(stream, codec_id, flags, pts, dts, data)`.
    pub fn with_stream_callback<S, F>(on_stream: S, on_frame: F) -> Self
    where
        S: FnMut(i32, i32, &[u8], bool) + Send + Sync + 'static,
        F: FnMut(i32, i32, i32, i64, i64, &[u8]) + Send + Sync + 'static,
    {
        let cbs = Box::new(PsDecoderCallbacks {
            on_stream: Some(Box::new(on_stream)),
            on_frame: Box::new(on_frame),
        });
        let user_data = Box::into_raw(cbs) as *mut ::std::os::raw::c_void;
        Self {
            ctx: unsafe {
                mk_ps_decoder_create(
                    Some(on_ps_decoder_stream),
                    Some(on_ps_decoder_frame),
                    user_data,
                )
            },
            user_data,
        }
    }

    /// Feeds raw MPEG-PS bytes into the decoder; callbacks fire synchronously as frames are parsed.
    pub fn input(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        unsafe {
            mk_ps_decoder_input(
                self.ctx,
                data.as_ptr() as *const ::std::os::raw::c_char,
                data.len(),
            );
        }
    }
}

impl Drop for PsDecoder {
    fn drop(&mut self) {
        unsafe {
            mk_ps_decoder_release(self.ctx);
            if !self.user_data.is_null() {
                let _ = Box::from_raw(self.user_data as *mut PsDecoderCallbacks);
            }
        }
    }
}

unsafe impl Send for PsDecoder {}
