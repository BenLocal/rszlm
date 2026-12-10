use rszlm_sys::*;

use crate::const_str_to_ptr;

/// Starts an event-triggered MP4 clip recording: captures `back_ms` before and `forward_ms`
/// after the current moment, saving to relative `path` (including filename). Returns `true` on success.
pub fn recorder_start_task(
    vhost: &str,
    app: &str,
    stream: &str,
    path: &str,
    back_ms: u32,
    forward_ms: u32,
) -> bool {
    let vhost = const_str_to_ptr!(vhost);
    let app = const_str_to_ptr!(app);
    let stream = const_str_to_ptr!(stream);
    let path = const_str_to_ptr!(path);
    unsafe {
        mk_recorder_start_task(
            vhost.as_ptr(),
            app.as_ptr(),
            stream.as_ptr(),
            path.as_ptr(),
            back_ms,
            forward_ms,
        ) == 1
    }
}

pub struct FlvRecorder(mk_flv_recorder);

impl FlvRecorder {
    pub fn new() -> Self {
        Self(unsafe { mk_flv_recorder_create() })
    }

    pub fn start(&self, vhost: &str, app: &str, stream: &str, file_path: &str) -> i32 {
        let vhost = const_str_to_ptr!(vhost);
        let app = const_str_to_ptr!(app);
        let stream = const_str_to_ptr!(stream);
        let file_path = const_str_to_ptr!(file_path);
        unsafe {
            mk_flv_recorder_start(
                self.0,
                vhost.as_ptr(),
                app.as_ptr(),
                stream.as_ptr(),
                file_path.as_ptr(),
            )
        }
    }
}

impl Default for FlvRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for FlvRecorder {
    fn drop(&mut self) {
        unsafe { mk_flv_recorder_release(self.0) }
    }
}

unsafe impl Send for FlvRecorder {}

pub struct Recorder;

impl Recorder {
    /// Returns whether the stream is currently being recorded.
    /// - `typ`:
    ///   - 0: HLS
    ///   - 1: MP4
    pub fn is_recording(typ: u32, vhost: &str, app: &str, stream: &str) -> bool {
        let vhost = const_str_to_ptr!(vhost);
        let app = const_str_to_ptr!(app);
        let stream = const_str_to_ptr!(stream);
        unsafe {
            mk_recorder_is_recording(typ as i32, vhost.as_ptr(), app.as_ptr(), stream.as_ptr()) == 1
        }
    }

    pub fn start(
        typ: u32,
        vhost: &str,
        app: &str,
        stream: &str,
        file_path: &str,
        max_seconds: usize,
    ) -> i32 {
        let vhost = const_str_to_ptr!(vhost);
        let app = const_str_to_ptr!(app);
        let stream = const_str_to_ptr!(stream);
        let file_path = const_str_to_ptr!(file_path);

        unsafe {
            mk_recorder_start(
                typ as i32,
                vhost.as_ptr(),
                app.as_ptr(),
                stream.as_ptr(),
                file_path.as_ptr(),
                max_seconds,
            )
        }
    }

    pub fn stop(typ: u32, vhost: &str, app: &str, stream: &str) -> i32 {
        let vhost = const_str_to_ptr!(vhost);
        let app = const_str_to_ptr!(app);
        let stream = const_str_to_ptr!(stream);
        unsafe { mk_recorder_stop(typ as i32, vhost.as_ptr(), app.as_ptr(), stream.as_ptr()) }
    }
}
