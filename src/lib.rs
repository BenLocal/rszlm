#[cfg(feature = "tokio")]
pub mod action;
#[cfg(feature = "tokio")]
pub mod async_api;
pub mod event;
pub mod frame;
pub mod httpclient;
pub mod init;
pub mod media;
pub mod mpeg;
pub mod obj;
pub mod player;
pub mod pusher;
pub mod recorder;
pub mod server;
pub mod tcp;
pub mod thread;
#[cfg(feature = "transcode")]
pub mod transcode;
pub mod util;
#[cfg(feature = "webrtc")]
pub mod webrtc;

/// Converts a C `const char *` to an owned `String`.
///
/// Null-safe: ZLMediaKit may hand a null pointer (e.g. an empty error message),
/// and `CStr::from_ptr(null)` is UB, so a null pointer yields an empty `String`.
/// The pointer expression is evaluated exactly once.
#[macro_export]
macro_rules! const_ptr_to_string {
    ($a:ident) => {{
        let __p = $a;
        if __p.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr(__p).to_string_lossy().into_owned()
        }
    }};
    ($a:expr) => {{
        let __p = $a;
        if __p.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr(__p).to_string_lossy().into_owned()
        }
    }};
    ($a:ident, $def:literal) => {{
        let __p = $a;
        if __p.is_null() {
            Ok($def)
        } else {
            Ok(std::ffi::CStr::from_ptr(__p).to_str().map_or($def, |x| x))
        }
    }};
}

#[macro_export]
macro_rules! const_str_to_ptr {
    ($a:ident) => {{
        let __bytes = $a.as_bytes();
        std::ffi::CString::new(__bytes).unwrap_or_else(|e| {
            std::ffi::CString::new(&__bytes[..e.nul_position()])
                .expect("prefix before first NUL contains no NUL")
        })
    }};
    ($a:expr) => {{
        let __bytes = $a.as_bytes();
        std::ffi::CString::new(__bytes).unwrap_or_else(|e| {
            std::ffi::CString::new(&__bytes[..e.nul_position()])
                .expect("prefix before first NUL contains no NUL")
        })
    }};
    ($a:expr, $default:expr) => {{
        let __s = $a.unwrap_or($default);
        let __bytes = __s.as_bytes();
        std::ffi::CString::new(__bytes).unwrap_or_else(|e| {
            std::ffi::CString::new(&__bytes[..e.nul_position()])
                .expect("prefix before first NUL contains no NUL")
        })
    }};
}

#[macro_export]
macro_rules! box_to_mut_void_ptr {
    ($a:ident) => {
        Box::into_raw(Box::new($a)) as *mut _
    };
    ($a:expr) => {
        Box::into_raw(Box::new($a)) as *mut _
    };
}

/// Runs an FFI callback body, catching any panic so it can never unwind across
/// the C boundary (unwinding into C is undefined behavior / aborts the process).
///
/// On panic the default panic hook still prints the message; this swallows the
/// unwind and returns `R::default()` (`()` for the common void callbacks, `0`
/// for the `c_int`-returning ones). Wrap every `extern "C"` trampoline with it.
pub(crate) fn ffi_guard<R: Default>(f: impl FnOnce() -> R) -> R {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_default()
}

/// Converts a ZLMediaKit heap-allocated C string (`_strdup` / `malloc`) into an
/// owned `String` and frees the C buffer via `mk_free`.
///
/// # Safety
/// `ptr` must be null or a valid NUL-terminated string allocated by ZLMediaKit
/// that must be released with `mk_free`.
pub(crate) unsafe fn c_str_to_string_and_free(ptr: *mut ::std::os::raw::c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let s = std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned();
    rszlm_sys::mk_free(ptr.cast());
    s
}

/// Generates the `extern "C"` deleter passed as ZLMediaKit's `on_user_data_free`:
/// reclaims a callback of type `$cb_ty` that was boxed and leaked via
/// [`box_to_mut_void_ptr!`] when ZLMediaKit's `shared_ptr` deleter fires.
///
/// Usage: `crate::free_boxed_cb!(free_xxx_cb, OnXxxCallbackFn);` (visibility
/// optional, e.g. `crate::free_boxed_cb!(pub(crate) free_xxx_cb, OnXxxCallbackFn);`).
macro_rules! free_boxed_cb {
    ($vis:vis $free_fn:ident, $cb_ty:ty) => {
        /// Frees the boxed callback when ZLMediaKit's shared_ptr deleter fires.
        $vis extern "C" fn $free_fn(user_data: *mut ::std::os::raw::c_void) {
            $crate::ffi_guard(|| {
                if !user_data.is_null() {
                    unsafe {
                        let _ = Box::from_raw(user_data as *mut $cb_ty);
                    }
                }
            });
        }
    };
}
pub(crate) use free_boxed_cb;

pub const DEFAULT_VHOST: &str = "__defaultVhost__";

#[cfg(test)]
pub(crate) mod test_helpers {
    use std::sync::{Mutex, Once, OnceLock};

    pub(crate) static EVENT_LOCK: Mutex<()> = Mutex::new(());
    const TEST_THREAD_NUM: usize = 2;

    static INIT: Once = Once::new();
    static POOL_THREADS: OnceLock<Vec<crate::thread::EventThread<'static>>> = OnceLock::new();

    fn collect_pool_threads(
        fetch: fn() -> crate::thread::EventThread<'static>,
        expected: usize,
    ) -> Vec<crate::thread::EventThread<'static>> {
        let mut threads = Vec::with_capacity(expected);
        for _ in 0..expected * 4 {
            let t = fetch();
            if !threads.contains(&t) {
                threads.push(t);
                if threads.len() == expected {
                    break;
                }
            }
        }
        threads
    }

    extern "C" fn cleanup_zlm_servers() {
        crate::server::stop_all_server();
        // On POSIX, flush async socket-close callbacks queued across every poller
        // thread before `~EventPollerPool` runs during static destruction so no poller
        // thread stays detached in `_pending_delete`. Skip on Windows, where
        // `ExitProcess` terminates background threads before `atexit` handlers run.
        #[cfg(not(target_os = "windows"))]
        if let Some(threads) = POOL_THREADS.get() {
            for _ in 0..2 {
                for t in threads {
                    t.sync_do(|| {});
                }
            }
        }
    }

    extern "C" {
        fn atexit(cb: extern "C" fn()) -> std::os::raw::c_int;
    }

    /// Initializes the global ZLMediaKit environment once for the test binary.
    pub(crate) fn init_zlm() {
        INIT.call_once(|| {
            crate::init::EnvInitBuilder::new()
                .thread_num(TEST_THREAD_NUM as i32)
                .log_level(2)
                .log_mask((rszlm_sys::LOG_CONSOLE | rszlm_sys::LOG_CALLBACK) as i32)
                .build();
            // Eagerly construct EventPollerPool/WorkThreadPool Meyer's singletons before
            // registering `atexit` so LIFO teardown stops global servers while pollers are alive.
            let mut all_threads =
                collect_pool_threads(crate::thread::EventThread::from_pool, TEST_THREAD_NUM);
            all_threads.extend(collect_pool_threads(
                crate::thread::EventThread::from_work_pool,
                TEST_THREAD_NUM,
            ));
            let _ = POOL_THREADS.set(all_threads);
            unsafe {
                atexit(cleanup_zlm_servers);
            }
        });
    }

    /// Minimal valid 16x16 H264 Baseline SPS Annex-B NALU.
    pub(crate) const H264_SPS: &[u8] = &[
        0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x0a, 0xdd, 0xec, 0x04, 0x40, 0x00, 0x00, 0x03,
        0x00, 0x40, 0x00, 0x00, 0x0c, 0x83, 0xc4, 0x89, 0xe0,
    ];

    /// Minimal valid 16x16 H264 Baseline PPS Annex-B NALU.
    pub(crate) const H264_PPS: &[u8] = &[0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x0f, 0x2c, 0x80];

    /// Minimal valid 16x16 H264 Baseline IDR Annex-B NALU.
    pub(crate) const H264_IDR: &[u8] = &[
        0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x04, 0xbc, 0x98, 0xa0, 0x00, 0x38, 0xa3, 0x80,
    ];
}

#[cfg(all(test, feature = "tokio"))]
mod async_test;
#[cfg(test)]
mod event_test;
#[cfg(test)]
mod frame_test;
#[cfg(test)]
mod httpclient_test;
#[cfg(test)]
mod init_test;
#[cfg(test)]
mod media_test;
#[cfg(test)]
mod mpeg_test;
#[cfg(test)]
mod obj_test;
#[cfg(test)]
mod player_test;
#[cfg(test)]
mod pusher_test;
#[cfg(test)]
mod recorder_test;
#[cfg(test)]
mod server_test;
#[cfg(test)]
mod tcp_test;
#[cfg(test)]
mod thread_test;
#[cfg(all(test, feature = "transcode"))]
mod transcode_test;
#[cfg(test)]
mod util_test;
#[cfg(all(test, feature = "webrtc"))]
mod webrtc_test;
