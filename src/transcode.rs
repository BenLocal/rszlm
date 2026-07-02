//! FFmpeg 解码/像素转换（mk_transcode.h）安全包装。
//!
//! 需要 ZLMediaKit 编译时开启 `ENABLE_FFMPEG`，否则 `libmk_api` 不导出本模块
//! 依赖的符号（源码里无 stub 分支），最终链接可执行文件时会失败——因此整个
//! 模块在 `transcode` feature 后面（默认关闭）。预编译下载产物未开 FFmpeg，
//! 使用本模块需自备 FFmpeg 版 ZLM（`ZLM_DIR` 指向本地安装或源码构建）。

use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, frame::Frame, obj::Track};

/// FFmpeg 解码器（mk_decoder）。
///
/// 输入 [`Frame`]（压缩帧），解码结果以 [`FramePix`] 从 [`on_decode`](Decoder::on_decode)
/// 回调吐出。
pub struct Decoder {
    ctx: mk_decoder,
    flush_on_drop: bool,
}

impl Decoder {
    /// 创建解码器；`thread_num` 为 0 时自动。失败（如 codec 不支持）返回 None。
    pub fn new(track: &Track, thread_num: i32) -> Option<Self> {
        let ctx = unsafe { mk_decoder_create(track.inner(), thread_num) };
        (!ctx.is_null()).then_some(Self {
            ctx,
            flush_on_drop: false,
        })
    }

    /// 创建解码器并指定偏好的 ffmpeg codec 名列表（越靠前优先级越高，例如
    /// `["libopenh264", "h264_nvdec"]`）；codec 不存在或与 track 类型不匹配时
    /// 回退 ZLM 内部默认列表。
    pub fn with_codec_preference(
        track: &Track,
        thread_num: i32,
        codec_names: &[&str],
    ) -> Option<Self> {
        let names: Vec<std::ffi::CString> = codec_names
            .iter()
            .map(|s| std::ffi::CString::new(s.as_bytes().to_vec()).unwrap())
            .collect();
        let mut ptrs: Vec<*const std::os::raw::c_char> = names.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let ctx = unsafe { mk_decoder_create2(track.inner(), thread_num, ptrs.as_mut_ptr()) };
        (!ctx.is_null()).then_some(Self {
            ctx,
            flush_on_drop: false,
        })
    }

    /// Drop 时是否等待所有帧解码完成（默认 false：立即释放，可能丢弃在途帧）。
    pub fn set_flush_on_drop(&mut self, flush: bool) {
        self.flush_on_drop = flush;
    }

    /// 解码一帧。`async_` 为 true 时异步解码（结果从 [`on_decode`](Decoder::on_decode)
    /// 回调吐出）；`enable_merge` 把相同时间戳的 slice 合并后再送解码器（部分流需要）。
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

    /// 设置异步解码最大帧缓存积压数。
    pub fn set_max_async_frame_size(&self, size: usize) {
        unsafe { mk_decoder_set_max_async_frame_size(self.ctx, size) }
    }

    /// 设置解码输出回调（在 ZLM 解码线程上触发）。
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

    /// FFmpeg 原始 `AVCodecContext` 逃生舱（只读指针，生命周期同本解码器）。
    pub fn av_codec_context(&self) -> *const AVCodecContext {
        unsafe { mk_decoder_get_context(self.ctx) }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { mk_decoder_release(self.ctx, self.flush_on_drop as i32) }
    }
}

// 解码器可跨线程移动（ZLM 内部 shared_ptr 管理）；但 mk_decoder_decode 的同步
// 路径不保证可并发重入，故只实现 Send 不实现 Sync。
unsafe impl Send for Decoder {}

type OnDecodeCallbackFn = Box<dyn FnMut(FramePix) + Send + Sync + 'static>;

/// Frees the boxed decode callback when ZLMediaKit's shared_ptr deleter fires.
extern "C" fn free_on_decode_cb(user_data: *mut ::std::os::raw::c_void) {
    crate::ffi_guard(|| {
        if !user_data.is_null() {
            unsafe {
                let _ = Box::from_raw(user_data as *mut OnDecodeCallbackFn);
            }
        }
    });
}

extern "C" fn on_decode_frame(user_data: *mut ::std::os::raw::c_void, frame: mk_frame_pix) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnDecodeCallbackFn = std::mem::transmute(user_data);
        // 回调入参归调用方所有：加一个引用交给闭包，FramePix Drop 时减引用
        cb(FramePix(mk_frame_pix_ref(frame)));
    });
}

/// 解码后的像素帧（引用计数；Clone 加引用、Drop 减引用）。
pub struct FramePix(mk_frame_pix);

impl FramePix {
    /// 从 FFmpeg `AVFrame` 构造（ZLM 侧会对 AVFrame 加引用）。
    ///
    /// # Safety
    /// `frame` 必须是有效的 `AVFrame` 指针。
    pub unsafe fn from_av_frame(frame: *mut AVFrame) -> Option<Self> {
        let p = mk_frame_pix_from_av_frame(frame);
        (!p.is_null()).then_some(Self(p))
    }

    /// 无内存拷贝地从平面缓冲构造。
    ///
    /// # Safety
    /// `plane_data` 中每个 `mk_buffer` 必须有效，`line_size` 与其一一对应
    /// （长度不小于 `plane_data`）。
    pub unsafe fn from_planes(plane_data: &mut [mk_buffer], line_size: &mut [i32]) -> Option<Self> {
        assert!(line_size.len() >= plane_data.len());
        let p = mk_frame_pix_from_buffer(
            plane_data.as_mut_ptr(),
            line_size.as_mut_ptr(),
            plane_data.len() as i32,
        );
        (!p.is_null()).then_some(Self(p))
    }

    /// FFmpeg 原始 `AVFrame` 逃生舱（生命周期同本帧引用）。
    pub fn av_frame(&self) -> *mut AVFrame {
        unsafe { mk_frame_pix_get_av_frame(self.0) }
    }

    pub fn width(&self) -> i32 {
        unsafe { mk_get_av_frame_width(self.av_frame()) }
    }

    pub fn height(&self) -> i32 {
        unsafe { mk_get_av_frame_height(self.av_frame()) }
    }

    /// `AVPixelFormat` 值（如 AV_PIX_FMT_BGR24 == 3）。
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

    /// 第 `plane` 平面的数据指针（有效字节数由像素格式、line_size 与高度决定，
    /// 解引用需调用方保证 `plane` 合法）。
    pub fn plane_data(&self, plane: usize) -> *mut u8 {
        unsafe { *mk_get_av_frame_data(self.av_frame()).add(plane) }
    }

    /// 第 `plane` 平面的 line size。
    pub fn line_size(&self, plane: usize) -> i32 {
        unsafe { *mk_get_av_frame_line_size(self.av_frame()).add(plane) }
    }

    /// 替换第 `plane` 平面的数据指针。
    ///
    /// # Safety
    /// `data` 的生命周期必须覆盖本帧的所有使用；`plane` 必须合法。
    pub unsafe fn set_plane_data(&self, data: *mut u8, plane: i32) {
        mk_set_av_frame_data(self.av_frame(), data, plane)
    }

    /// 替换第 `plane` 平面的 line size。
    ///
    /// # Safety
    /// `plane` 必须合法，且与数据布局一致。
    pub unsafe fn set_line_size(&self, line_size: i32, plane: i32) {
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

// 引用计数的共享帧，跨线程传递安全；只读访问器不修改共享状态，但 set_* 无同步，
// 故只实现 Send 不实现 Sync。
unsafe impl Send for FramePix {}

/// ffmpeg `SwsContext`（像素格式/尺寸转换）包装。
pub struct SwsScale(mk_swscale);

impl SwsScale {
    /// `output` 为 `AVPixelFormat` 值（如 AV_PIX_FMT_BGR24 == 3）；
    /// `width`/`height` 置 0 表示与输入一致。
    pub fn new(output: i32, width: i32, height: i32) -> Self {
        Self(unsafe { mk_swscale_create(output, width, height) })
    }

    /// 转换并返回新帧；失败返回 None。
    pub fn convert(&self, frame: &FramePix) -> Option<FramePix> {
        let p = unsafe { mk_swscale_input_frame2(self.0, frame.0) };
        (!p.is_null()).then_some(FramePix(p))
    }

    /// 转换到调用方提供的缓冲。返回 `sws_scale()` 的输出 slice 高度。
    ///
    /// # Safety
    /// `out` 必须指向足以容纳目标格式整帧数据的缓冲。
    pub unsafe fn convert_into(&self, frame: &FramePix, out: *mut u8) -> i32 {
        mk_swscale_input_frame(self.0, frame.0, out)
    }
}

impl Drop for SwsScale {
    fn drop(&mut self) {
        unsafe { mk_swscale_release(self.0) }
    }
}

// SwsContext 不支持并发调用：只 Send 不 Sync。
unsafe impl Send for SwsScale {}
