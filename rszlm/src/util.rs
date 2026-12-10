//! Utility functions wrapping ZLMediaKit's `mk_util.h`.

use rszlm_sys::*;

use crate::{c_str_to_string_and_free, const_str_to_ptr};

/// Returns the full path of the current executable.
pub fn exe_path() -> String {
    unsafe { c_str_to_string_and_free(mk_util_get_exe_path()) }
}

/// Returns the directory containing the current executable, or the absolute path
/// of `relative_path` resolved against that directory when provided.
pub fn exe_dir(relative_path: Option<&str>) -> String {
    let rel = relative_path.map(|s| const_str_to_ptr!(s));
    let ptr = rel.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
    unsafe { c_str_to_string_and_free(mk_util_get_exe_dir(ptr)) }
}

/// Returns ZLMediaKit's current monotonic timestamp in milliseconds.
pub fn current_millisecond() -> u64 {
    unsafe { mk_util_get_current_millisecond() }
}

/// Formats the current local time using `strftime` format `fmt` (e.g. `"%Y-%m-%d %H:%M:%S"`).
pub fn current_time_string(fmt: &str) -> String {
    let fmt = const_str_to_ptr!(fmt);
    unsafe { c_str_to_string_and_free(mk_util_get_current_time_string(fmt.as_ptr())) }
}

/// Formats `data` as a human-readable hex dump string.
pub fn hex_dump(data: &[u8]) -> String {
    if data.is_empty() {
        return String::new();
    }
    let len = i32::try_from(data.len()).expect("hex_dump slice exceeds i32::MAX");
    unsafe {
        c_str_to_string_and_free(mk_util_hex_dump(
            data.as_ptr() as *const ::std::os::raw::c_void,
            len,
        ))
    }
}

/// Emits a log line through ZLMediaKit's logger (`level` 0..=4: Trace..Error).
pub fn log_printf(level: i32, file: &str, function: &str, line: i32, message: &str) {
    let file = const_str_to_ptr!(file);
    let function = const_str_to_ptr!(function);
    let message = const_str_to_ptr!(message);
    unsafe {
        mk_log_printf(
            level,
            file.as_ptr(),
            function.as_ptr(),
            line,
            c"%s".as_ptr(),
            message.as_ptr(),
        );
    }
}
