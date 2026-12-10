//! Safe wrappers for FFmpeg decoding and pixel-format conversion (`mk_transcode.h`).
//!
//! Requires ZLMediaKit built with `ENABLE_FFMPEG`; otherwise `libmk_api` does not export
//! these symbols (there are no stubs in upstream source) and linking executables fails.
//! Therefore this module is gated behind the opt-in `transcode` feature.

use rszlm_sys::*;

use crate::{
    box_to_mut_void_ptr,
    frame::Frame,
    obj::{CodecId, Track},
};

/// FFmpeg decoder (`mk_decoder`).
///
/// Accepts compressed [`Frame`]s and emits decoded [`FramePix`] values through
/// [`on_decode`](Decoder::on_decode).
pub struct Decoder {
    ctx: mk_decoder,
    flush_on_drop: bool,
}

impl Decoder {
    /// Creates a decoder; `thread_num == 0` selects the count automatically.
    /// Returns `None` on failure (e.g. unsupported codec).
    ///
    /// Note: ZLMediaKit tries hardware decoders (`*_nvmpi`, `*_cuvid`,
    /// `*_videotoolbox`, `*_qsv`) before software decoders. In headless/VM
    /// environments where a hardware decoder can open without working hardware,
    /// use [`Decoder::software`] or [`Decoder::with_codec_preference`].
    pub fn new(track: &Track, thread_num: i32) -> Option<Self> {
        let ctx = unsafe { mk_decoder_create(track.inner(), thread_num) };
        (!ctx.is_null()).then_some(Self {
            ctx,
            flush_on_drop: false,
        })
    }

    /// Creates a software-first decoder for `track`, bypassing hardware decoder
    /// probes such as `*_qsv` or `*_cuvid` that can fail at packet decode time on
    /// headless hosts. Falls back to [`Decoder::new`] for codecs without an
    /// explicit software override.
    pub fn software(track: &Track, thread_num: i32) -> Option<Self> {
        let codec_id = track.get_codec_id();
        let table: [(CodecId, &[&str]); 10] = [
            (CodecId::H264, &["h264", "libopenh264"]),
            (CodecId::H265, &["hevc"]),
            (CodecId::VP8, &["vp8"]),
            (CodecId::VP9, &["vp9"]),
            (CodecId::AV1, &["av1", "libdav1d"]),
            (CodecId::JPEG, &["mjpeg"]),
            (CodecId::AAC, &["aac"]),
            (CodecId::G711A, &["pcm_alaw"]),
            (CodecId::G711U, &["pcm_mulaw"]),
            (CodecId::Opus, &["opus"]),
        ];
        let prefs = table.into_iter().find_map(|(id, names)| {
            (<CodecId as Into<i32>>::into(id) == codec_id).then_some(names)
        });
        match prefs {
            Some(names) => Self::with_codec_preference(track, thread_num, names),
            None => Self::new(track, thread_num),
        }
    }

    /// Creates a decoder with an ordered list of preferred FFmpeg codec names
    /// (highest priority first, e.g. `["libopenh264", "h264_nvdec"]`); falls back to
    /// ZLMediaKit's default list if a codec is unavailable or incompatible with `track`.
    pub fn with_codec_preference(
        track: &Track,
        thread_num: i32,
        codec_names: &[&str],
    ) -> Option<Self> {
        let names: Vec<std::ffi::CString> = codec_names
            .iter()
            .filter_map(|s| std::ffi::CString::new(s.as_bytes()).ok())
            .collect();
        let mut ptrs: Vec<*const std::os::raw::c_char> = names.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let ctx = unsafe { mk_decoder_create2(track.inner(), thread_num, ptrs.as_mut_ptr()) };
        (!ctx.is_null()).then_some(Self {
            ctx,
            flush_on_drop: false,
        })
    }

    /// Configures whether `Drop` waits for buffered frames to finish decoding
    /// (default `false`: releases immediately, potentially dropping queued frames).
    pub fn set_flush_on_drop(&mut self, flush: bool) {
        self.flush_on_drop = flush;
    }

    /// Decodes one frame. When `async_` is `true`, decoding runs asynchronously and emits
    /// results via [`on_decode`](Decoder::on_decode); `enable_merge` merges slices sharing
    /// the same timestamp before feeding the decoder (needed by some streams).
    pub fn decode(&self, frame: &Frame, async_: bool, enable_merge: bool) {
        unsafe {
            mk_decoder_decode(
                self.ctx,
                frame.as_c_ptr(),
                async_ as i32,
                enable_merge as i32,
            )
        }
    }

    /// Sets the maximum queued frame count for asynchronous decoding.
    pub fn set_max_async_frame_size(&self, size: usize) {
        unsafe { mk_decoder_set_max_async_frame_size(self.ctx, size) }
    }

    /// Sets the decoded-frame callback (invoked on ZLMediaKit's decoder thread).
    pub fn on_decode<T>(&self, cb: T)
    where
        T: FnMut(FramePix) + Send + Sync + 'static,
    {
        self.on_decode_inner(Box::new(cb));
    }

    fn on_decode_inner(&self, cb: OnDecodeCallbackFn) {
        unsafe {
            mk_decoder_set_cb2(
                self.ctx,
                Some(on_decode_frame),
                box_to_mut_void_ptr!(cb),
                Some(free_on_decode_cb),
            )
        }
    }

    /// Escape hatch returning the raw FFmpeg `AVCodecContext` pointer (valid for this decoder's lifetime).
    pub fn av_codec_context(&self) -> *const AVCodecContext {
        unsafe { mk_decoder_get_context(self.ctx) }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { mk_decoder_release(self.ctx, self.flush_on_drop as i32) }
    }
}

// The inner object can be moved across threads (`shared_ptr`-managed in C++),
// but synchronous `mk_decoder_decode` is not reentrant-safe, so implement `Send` without `Sync`.
unsafe impl Send for Decoder {}

type OnDecodeCallbackFn = Box<dyn FnMut(FramePix) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_on_decode_cb, OnDecodeCallbackFn);

extern "C" fn on_decode_frame(user_data: *mut ::std::os::raw::c_void, frame: mk_frame_pix) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnDecodeCallbackFn = &mut *(user_data as *mut OnDecodeCallbackFn);
        // Callback argument is borrowed: retain a ref for the closure; `FramePix::drop` releases it.
        cb(FramePix(mk_frame_pix_ref(frame)));
    });
}

/// Decoded pixel frame (reference-counted; `Clone` increments refcount, `Drop` decrements).
pub struct FramePix(mk_frame_pix);

impl FramePix {
    /// Constructs from an FFmpeg `AVFrame` (ZLMediaKit retains a reference to `frame`).
    ///
    /// # Safety
    /// `frame` must be a valid `AVFrame` pointer.
    pub unsafe fn from_av_frame(frame: *mut AVFrame) -> Option<Self> {
        let p = mk_frame_pix_from_av_frame(frame);
        (!p.is_null()).then_some(Self(p))
    }

    /// Zero-copy construction from planar buffers.
    ///
    /// # Safety
    /// Each `mk_buffer` in `plane_data` must be valid, and `line_size.len() >= plane_data.len()`.
    pub unsafe fn from_planes(plane_data: &mut [mk_buffer], line_size: &mut [i32]) -> Option<Self> {
        assert!(line_size.len() >= plane_data.len());
        let p = mk_frame_pix_from_buffer(
            plane_data.as_mut_ptr(),
            line_size.as_mut_ptr(),
            plane_data.len() as i32,
        );
        (!p.is_null()).then_some(Self(p))
    }

    /// Escape hatch returning the raw FFmpeg `AVFrame` pointer (valid for this `FramePix` ref).
    pub fn av_frame(&self) -> *mut AVFrame {
        unsafe { mk_frame_pix_get_av_frame(self.0) }
    }

    pub fn width(&self) -> i32 {
        unsafe { mk_get_av_frame_width(self.av_frame()) }
    }

    pub fn height(&self) -> i32 {
        unsafe { mk_get_av_frame_height(self.av_frame()) }
    }

    /// `AVPixelFormat` integer value (e.g. `AV_PIX_FMT_BGR24 == 3`).
    pub fn format(&self) -> i32 {
        unsafe { mk_get_av_frame_format(self.av_frame()) }
    }

    pub fn dts(&self) -> i64 {
        unsafe { mk_get_av_frame_dts(self.av_frame()) }
    }

    pub fn pts(&self) -> i64 {
        unsafe { mk_get_av_frame_pts(self.av_frame()) }
    }

    pub fn set_width(&self, width: i32) {
        unsafe { mk_set_av_frame_width(self.av_frame(), width) }
    }

    pub fn set_height(&self, height: i32) {
        unsafe { mk_set_av_frame_height(self.av_frame(), height) }
    }

    pub fn set_format(&self, format: i32) {
        unsafe { mk_set_av_frame_format(self.av_frame(), format) }
    }

    pub fn set_dts(&self, dts: i64) {
        unsafe { mk_set_av_frame_dts(self.av_frame(), dts) }
    }

    pub fn set_pts(&self, pts: i64) {
        unsafe { mk_set_av_frame_pts(self.av_frame(), pts) }
    }

    /// Data pointer for `plane` (valid byte extent depends on pixel format, `line_size`, and height;
    /// returns null if `plane >= AV_NUM_DATA_POINTERS` (8) or the underlying frame pointer is null).
    pub fn plane_data(&self, plane: usize) -> *mut u8 {
        const AV_NUM_DATA_POINTERS: usize = 8;
        if plane >= AV_NUM_DATA_POINTERS {
            return std::ptr::null_mut();
        }
        unsafe {
            let ptr = mk_get_av_frame_data(self.av_frame());
            if ptr.is_null() {
                std::ptr::null_mut()
            } else {
                *ptr.add(plane)
            }
        }
    }

    /// Line size (stride) in bytes for `plane`; returns `0` if `plane >= 8` or the underlying pointer is null.
    pub fn line_size(&self, plane: usize) -> i32 {
        const AV_NUM_DATA_POINTERS: usize = 8;
        if plane >= AV_NUM_DATA_POINTERS {
            return 0;
        }
        unsafe {
            let ptr = mk_get_av_frame_line_size(self.av_frame());
            if ptr.is_null() {
                0
            } else {
                *ptr.add(plane)
            }
        }
    }

    /// Replaces the data pointer for `plane`.
    ///
    /// # Safety
    /// `data` must outlive all uses of this frame, and `plane` must be in `0..8`.
    pub unsafe fn set_plane_data(&self, data: *mut u8, plane: i32) {
        assert!((0..8).contains(&plane), "plane out of bounds: {plane}");
        mk_set_av_frame_data(self.av_frame(), data, plane)
    }

    /// Replaces the line size for `plane`.
    ///
    /// # Safety
    /// `plane` must be in `0..8` and `line_size` must match the buffer layout.
    pub unsafe fn set_line_size(&self, line_size: i32, plane: i32) {
        assert!((0..8).contains(&plane), "plane out of bounds: {plane}");
        mk_set_av_frame_line_size(self.av_frame(), line_size, plane)
    }
}

impl Clone for FramePix {
    fn clone(&self) -> Self {
        Self(unsafe { mk_frame_pix_ref(self.0) })
    }
}

impl Drop for FramePix {
    fn drop(&mut self) {
        unsafe { mk_frame_pix_unref(self.0) }
    }
}

// Reference-counted frame safe to send across threads; `set_*` mutators are unsynchronized,
// so implement `Send` without `Sync`.
unsafe impl Send for FramePix {}

/// FFmpeg `SwsContext` wrapper for pixel-format and resolution conversion.
pub struct SwsScale(mk_swscale);

impl SwsScale {
    /// `output` is an `AVPixelFormat` integer (e.g. `AV_PIX_FMT_BGR24 == 3`);
    /// `width`/`height` set to `0` keep the input dimensions.
    pub fn new(output: i32, width: i32, height: i32) -> Self {
        Self(unsafe { mk_swscale_create(output, width, height) })
    }

    /// Converts `frame` and returns a new [`FramePix`], or `None` on failure.
    pub fn convert(&self, frame: &FramePix) -> Option<FramePix> {
        let p = unsafe { mk_swscale_input_frame2(self.0, frame.0) };
        (!p.is_null()).then_some(FramePix(p))
    }

    /// Converts `frame` into the caller-provided output buffer. Returns `sws_scale()` output slice height.
    ///
    /// # Safety
    /// `out` must point to a buffer large enough for a full frame in the target format.
    pub unsafe fn convert_into(&self, frame: &FramePix, out: *mut u8) -> i32 {
        mk_swscale_input_frame(self.0, frame.0, out)
    }
}

impl Drop for SwsScale {
    fn drop(&mut self) {
        unsafe { mk_swscale_release(self.0) }
    }
}

// `SwsContext` is not thread-safe for concurrent calls: `Send` only, not `Sync`.
unsafe impl Send for SwsScale {}
