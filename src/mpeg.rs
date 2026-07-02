//! PS/TS 复用器（mk_mpeg_muxer）：把 [`Frame`] 复用为 PS 或 TS 字节流，
//! 输出从构造时传入的回调吐出（自定义传输 GB28181 PS 流等场景）。

use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, frame::Frame, obj::Track};

/// 复用输出回调：`(data, timestamp_ms, key_pos)`。`key_pos` 为 true 表示
/// 该段数据是关键帧起始位置（可作为切片/发送边界）。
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
        let cb: &mut OnMpegMuxerFrameCallbackFn = std::mem::transmute(user_data);
        let data = std::slice::from_raw_parts(frame as *const u8, size);
        cb(data, timestamp, key_pos != 0);
    });
}

/// PS/TS 复用器。用法：`new` → 逐个 [`init_track`](MpegMuxer::init_track) →
/// [`init_complete`](MpegMuxer::init_complete) → 循环 [`input_frame`](MpegMuxer::input_frame)。
pub struct MpegMuxer {
    ctx: mk_mpeg_muxer,
    user_data: *mut ::std::os::raw::c_void,
}

impl MpegMuxer {
    /// `is_ps` true 输出 PS 流，false 输出 TS 流；复用结果从 `cb` 吐出
    /// `(data, timestamp_ms, key_pos)`。
    pub fn new<T>(is_ps: bool, cb: T) -> Self
    where
        T: FnMut(&[u8], u64, bool) + Send + Sync + 'static,
    {
        Self::new_inner(is_ps, Box::new(cb))
    }

    fn new_inner(is_ps: bool, cb: OnMpegMuxerFrameCallbackFn) -> Self {
        let user_data = box_to_mut_void_ptr!(cb);
        Self {
            ctx: unsafe { mk_mpeg_muxer_create(Some(on_mpeg_muxer_frame), user_data, is_ps as i32) },
            user_data,
        }
    }

    /// 添加音视频 track（在 [`init_complete`](MpegMuxer::init_complete) 前调用）。
    pub fn init_track(&self, track: &Track) {
        unsafe { mk_mpeg_muxer_init_track(self.ctx, track.inner() as *mut ::std::os::raw::c_void) }
    }

    /// track 添加完毕，初始化完成。
    pub fn init_complete(&self) {
        unsafe { mk_mpeg_muxer_init_complete(self.ctx) }
    }

    /// 输入一帧待复用数据。
    pub fn input_frame(&self, frame: &Frame) -> bool {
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

// ZLM 内部对象可跨线程移动；但 input_frame 无内部同步，不支持并发调用，
// 故只 Send 不 Sync。
unsafe impl Send for MpegMuxer {}
