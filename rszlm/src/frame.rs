use std::{os::raw::c_char, sync::Arc};

use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, const_ptr_to_string, obj::Buffer, obj::CodecId};

pub struct Frame(mk_frame);

impl Frame {
    pub fn as_c_ptr(&self) -> mk_frame {
        self.0
    }

    // When `cb` is None, ZLMediaKit copies the input data internally.
    pub fn new<T: AsRef<[u8]>>(codec_id: CodecId, dts: u64, pts: u64, buf: T) -> Self {
        Self(unsafe {
            mk_frame_create(
                codec_id.into(),
                dts,
                pts,
                buf.as_ref().as_ptr() as *const c_char,
                buf.as_ref().len(),
                None,
                std::ptr::null_mut(),
            )
        })
    }

    pub fn new_zero_copy(codec_id: CodecId, dts: u64, pts: u64, data: Arc<[u8]>) -> Self {
        unsafe extern "C" fn release_arc_data(
            user_data: *mut ::std::os::raw::c_void,
            _ptr: *mut ::std::os::raw::c_char,
        ) {
            crate::ffi_guard(|| {
                if !user_data.is_null() {
                    // release the Arc
                    unsafe {
                        let _ = Box::from_raw(user_data as *mut Arc<[u8]>);
                    }
                }
            });
        }

        let data_ptr = data.as_ptr() as *const c_char;
        let data_len = data.len();

        let user_data = Box::into_raw(Box::new(data)) as *mut ::std::os::raw::c_void;

        Self(unsafe {
            mk_frame_create(
                codec_id.into(),
                dts,
                pts,
                data_ptr,
                data_len,
                Some(release_arc_data),
                user_data,
            )
        })
    }
}

impl Frame {
    /// Constructs a `Frame` from a raw C callback argument (increments refcount; decrements on Drop).
    ///
    /// # Safety
    /// `ptr` must be a valid `mk_frame` (typically a C callback parameter) that stays alive for this call.
    pub(crate) unsafe fn from_raw_ref(ptr: mk_frame) -> Self {
        Self(mk_frame_ref(ptr))
    }

    /// Codec ID matching [`CodecId`]'s `Into<i32>` value (0 H264 / 1 H265 / 2 AAC / ...).
    pub fn codec_id(&self) -> i32 {
        unsafe { mk_frame_codec_id(self.0) }
    }

    /// Returns the mapped [`CodecId`] if known.
    pub fn codec(&self) -> Option<CodecId> {
        CodecId::try_from(self.codec_id()).ok()
    }

    pub fn codec_name(&self) -> String {
        unsafe { const_ptr_to_string!(mk_frame_codec_name(self.0)) }
    }

    pub fn is_video(&self) -> bool {
        unsafe { mk_frame_is_video(self.0) != 0 }
    }

    /// Frame bytes including the protocol prefix (e.g. `00 00 00 01` for H264).
    pub fn data(&self) -> &[u8] {
        unsafe {
            let p = mk_frame_get_data(self.0);
            let n = mk_frame_get_data_size(self.0);
            if p.is_null() || n == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(p as *const u8, n)
            }
        }
    }

    /// Length of the protocol prefix (e.g. `4` for H264 `00 00 00 01`); `data()[prefix..]` is the raw payload.
    pub fn data_prefix_size(&self) -> usize {
        unsafe { mk_frame_get_data_prefix_size(self.0) }
    }

    pub fn dts(&self) -> u64 {
        unsafe { mk_frame_get_dts(self.0) }
    }

    pub fn pts(&self) -> u64 {
        unsafe { mk_frame_get_pts(self.0) }
    }

    /// Raw `MK_FRAME_FLAG_*` bitmask.
    pub fn flags(&self) -> u32 {
        unsafe { mk_frame_get_flags(self.0) }
    }

    pub fn is_key(&self) -> bool {
        self.flags() & MK_FRAME_FLAG_IS_KEY != 0
    }

    pub fn is_config(&self) -> bool {
        self.flags() & MK_FRAME_FLAG_IS_CONFIG != 0
    }

    pub fn is_drop_able(&self) -> bool {
        self.flags() & MK_FRAME_FLAG_DROP_ABLE != 0
    }

    pub fn is_not_decode_able(&self) -> bool {
        self.flags() & MK_FRAME_FLAG_NOT_DECODE_ABLE != 0
    }
}

impl Clone for Frame {
    fn clone(&self) -> Self {
        Self(unsafe { mk_frame_ref(self.0) })
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { mk_frame_unref(self.0) }
    }
}

unsafe impl Send for Frame {}
unsafe impl Sync for Frame {}

/// Frame merging mode (maps to ZLMediaKit's `FrameMerger` enum).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameMergerType {
    /// No merging.
    None = 0,
    /// Merge into a single buffer separated by H264 start codes (`00 00 00 01`).
    H264Prefix = 1,
    /// Merge into a single buffer separated by MP4 NAL length prefixes.
    Mp4NalSize = 2,
}

type OnFrameMergerCallbackFn = Box<dyn FnMut(u64, u64, Buffer, bool) + Send + Sync + 'static>;

extern "C" fn on_frame_merger_out(
    user_data: *mut ::std::os::raw::c_void,
    dts: u64,
    pts: u64,
    buffer: mk_buffer,
    have_key_frame: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnFrameMergerCallbackFn = &mut *(user_data as *mut OnFrameMergerCallbackFn);
        // C passes the address of a stack-allocated shared_ptr only valid during the callback; retain a ref.
        cb(dts, pts, Buffer::from_raw_ref(buffer), have_key_frame != 0);
    });
}

/// Frame merger: combines multiple slices/NALs sharing the same timestamp into one frame.
///
/// The callback `(dts, pts, buffer, have_key_frame)` fires synchronously inside
/// [`input`](FrameMerger::input) or [`flush`](FrameMerger::flush).
///
/// Note: ZLMediaKit retains the callback passed to `input` for subsequent `flush` calls,
/// so the closure is boxed at construction time and reclaimed on `Drop`.
pub struct FrameMerger {
    ctx: mk_frame_merger,
    user_data: *mut ::std::os::raw::c_void,
}

impl FrameMerger {
    pub fn new<T>(merge_type: FrameMergerType, cb: T) -> Self
    where
        T: FnMut(u64, u64, Buffer, bool) + Send + Sync + 'static,
    {
        Self::new_inner(merge_type, Box::new(cb))
    }

    fn new_inner(merge_type: FrameMergerType, cb: OnFrameMergerCallbackFn) -> Self {
        Self {
            ctx: unsafe { mk_frame_merger_create(merge_type as i32) },
            user_data: box_to_mut_void_ptr!(cb),
        }
    }

    /// Feeds one frame; synchronously invokes the callback when a merged unit is ready.
    pub fn input(&mut self, frame: &Frame) {
        unsafe {
            mk_frame_merger_input(
                self.ctx,
                frame.as_c_ptr(),
                Some(on_frame_merger_out),
                self.user_data,
            )
        }
    }

    /// Flushes any buffered frames using the callback supplied to `input`.
    pub fn flush(&mut self) {
        unsafe { mk_frame_merger_flush(self.ctx) }
    }

    /// Clears buffered frames without emitting output.
    pub fn clear(&mut self) {
        unsafe { mk_frame_merger_clear(self.ctx) }
    }
}

impl Drop for FrameMerger {
    fn drop(&mut self) {
        unsafe {
            mk_frame_merger_release(self.ctx);
            if !self.user_data.is_null() {
                // reclaim the boxed callback leaked into `user_data`
                let _ = Box::from_raw(self.user_data as *mut OnFrameMergerCallbackFn);
            }
        }
    }
}

// The inner C object can be moved across threads, but `input`/`flush` share a single
// stored callback without synchronization, so implement `Send` without `Sync`.
unsafe impl Send for FrameMerger {}

pub type OnH264SplitterFrameFn = Box<dyn FnMut(&[u8]) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_h264_splitter_cb, OnH264SplitterFrameFn);

unsafe extern "C" fn on_mk_h264_splitter_frame(
    user_data: *mut ::std::os::raw::c_void,
    _splitter: mk_h264_splitter,
    frame: *const ::std::os::raw::c_char,
    size: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        if frame.is_null() || size <= 0 {
            return;
        }
        let data = std::slice::from_raw_parts(frame as *const u8, size as usize);
        let cb: &mut OnH264SplitterFrameFn = &mut *(user_data as *mut OnH264SplitterFrameFn);
        cb(data);
    });
}

pub struct H264Splitter(mk_h264_splitter);

impl H264Splitter {
    pub fn new(on_frame: OnH264SplitterFrameFn, h265: bool) -> Self {
        let user_data: *mut ::std::os::raw::c_void = box_to_mut_void_ptr!(on_frame);
        Self(unsafe {
            mk_h264_splitter_create2(
                Some(on_mk_h264_splitter_frame),
                user_data,
                Some(free_h264_splitter_cb),
                h265 as i32,
            )
        })
    }

    pub fn input(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let len = i32::try_from(data.len()).expect("H264Splitter::input slice exceeds i32::MAX");
        unsafe { mk_h264_splitter_input_data(self.0, data.as_ptr() as *const c_char, len) }
    }
}

impl Drop for H264Splitter {
    fn drop(&mut self) {
        unsafe {
            mk_h264_splitter_release(self.0);
        }
    }
}

// The inner C splitter can be moved across threads, but `input` fires a shared
// `&mut OnH264SplitterFrameFn` closure without internal synchronization, so implement
// `Send` without `Sync`.
unsafe impl Send for H264Splitter {}
