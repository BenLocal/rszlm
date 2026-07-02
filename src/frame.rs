use std::{os::raw::c_char, sync::Arc};

use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, const_ptr_to_string, obj::Buffer, obj::CodecId};

pub struct Frame(mk_frame);

impl Frame {
    pub fn as_c_ptr(&self) -> mk_frame {
        self.0
    }

    // cb是None时, 内部会做数据拷贝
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
    /// 从 C 回调入参构造（加引用，Drop 时减引用）。
    ///
    /// # Safety
    /// `ptr` 必须是有效的 mk_frame（通常为 C 回调入参），且在本调用期间保持存活。
    pub(crate) unsafe fn from_raw_ref(ptr: mk_frame) -> Self {
        Self(mk_frame_ref(ptr))
    }

    /// 编码类型 id（与 [`CodecId`] 的 Into\<i32\> 值一致：0 H264/1 H265/2 AAC/…）。
    pub fn codec_id(&self) -> i32 {
        unsafe { mk_frame_codec_id(self.0) }
    }

    pub fn codec_name(&self) -> String {
        unsafe { const_ptr_to_string!(mk_frame_codec_name(self.0)) }
    }

    pub fn is_video(&self) -> bool {
        unsafe { mk_frame_is_video(self.0) != 0 }
    }

    /// 帧数据（含协议头，如 H264 的 00 00 00 01 前缀）。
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

    /// 协议头长度（如 H264 前缀 00 00 00 01 为 4）；`data()[prefix..]` 即裸负载。
    pub fn data_prefix_size(&self) -> usize {
        unsafe { mk_frame_get_data_prefix_size(self.0) }
    }

    pub fn dts(&self) -> u64 {
        unsafe { mk_frame_get_dts(self.0) }
    }

    pub fn pts(&self) -> u64 {
        unsafe { mk_frame_get_pts(self.0) }
    }

    /// 原始 flags 位（MK_FRAME_FLAG_*）。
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

/// 帧合并模式（对应 ZLM `FrameMerger` 枚举）。
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameMergerType {
    /// 不合并。
    None = 0,
    /// 合并为 H264 前缀（00 00 00 01）分隔的一段数据。
    H264Prefix = 1,
    /// 合并为 mp4 nal size 分隔的一段数据。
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
        let cb: &mut OnFrameMergerCallbackFn = std::mem::transmute(user_data);
        // C 侧传的是栈上 shared_ptr 的地址，只在回调内有效：加引用后交给闭包
        cb(dts, pts, Buffer::from_raw_ref(buffer), have_key_frame != 0);
    });
}

/// 帧合并器：把时间戳相同的多个 slice/nal 合并为一帧输出。
///
/// 回调 `(dts, pts, buffer, have_key_frame)` 在 [`input`](FrameMerger::input) /
/// [`flush`](FrameMerger::flush) 的调用栈内同步触发。
///
/// 注意：ZLM 会把 `input` 传入的回调保存下来供 `flush` 复用，因此闭包在构造时
/// 装箱、由本对象 Drop 时回收（不能用栈借用闭包）。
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

    /// 输入一帧；凑齐一个合并单元时同步触发构造时传入的回调。
    pub fn input(&self, frame: &Frame) {
        unsafe {
            mk_frame_merger_input(
                self.ctx,
                frame.as_c_ptr(),
                Some(on_frame_merger_out),
                self.user_data,
            )
        }
    }

    /// 冲刷缓冲中未输出的帧（复用最近一次 input 的回调）。
    pub fn flush(&self) {
        unsafe { mk_frame_merger_flush(self.ctx) }
    }

    /// 清空缓冲（不触发输出）。
    pub fn clear(&self) {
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

// ZLM 内部对象可跨线程移动；但 input/flush 复用同一存储回调，不支持并发调用，
// 故只 Send 不 Sync。
unsafe impl Send for FrameMerger {}

pub type OnH264SplitterFrameFn = Box<dyn FnMut(&[u8]) + Send + Sync + 'static>;
unsafe extern "C" fn on_mk_h264_splitter_frame(
    user_data: *mut ::std::os::raw::c_void,
    _splitter: mk_h264_splitter,
    frame: *const ::std::os::raw::c_char,
    size: ::std::os::raw::c_int,
) {
    crate::ffi_guard(|| unsafe {
        let data = std::slice::from_raw_parts(frame as *const u8, size as usize);
        let cb: &mut OnH264SplitterFrameFn = std::mem::transmute(user_data);
        cb(data);
    });
}

pub struct H264Splitter(mk_h264_splitter, *mut ::std::os::raw::c_void);

impl H264Splitter {
    pub fn new(on_frame: OnH264SplitterFrameFn, h265: bool) -> Self {
        let user_data: *mut ::std::os::raw::c_void = box_to_mut_void_ptr!(on_frame);
        Self(
            unsafe {
                mk_h264_splitter_create(Some(on_mk_h264_splitter_frame), user_data, h265 as i32)
            },
            user_data,
        )
    }

    pub fn input(&self, data: &[u8]) {
        unsafe {
            mk_h264_splitter_input_data(self.0, data.as_ptr() as *const c_char, data.len() as i32)
        }
    }
}

impl Drop for H264Splitter {
    fn drop(&mut self) {
        unsafe {
            mk_h264_splitter_release(self.0);
            if !self.1.is_null() {
                // reclaim the boxed callback leaked into `user_data`
                let _ = Box::from_raw(self.1 as *mut OnH264SplitterFrameFn);
            }
        }
    }
}

unsafe impl Send for H264Splitter {}
unsafe impl Sync for H264Splitter {}
