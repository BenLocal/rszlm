//! Asynchronous HTTP/HTTPS downloader and requester (`mk_httpclient.h`).

use rszlm_sys::*;

use crate::{
    box_to_mut_void_ptr, const_ptr_to_string, const_str_to_ptr,
    obj::{HttpBody, Parser},
};

type OnDownloadCompleteFn = Box<dyn FnMut(i32, String, String) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_download_complete_cb, OnDownloadCompleteFn);

extern "C" fn on_download_complete(
    user_data: *mut ::std::os::raw::c_void,
    code: ::std::os::raw::c_int,
    err_msg: *const ::std::os::raw::c_char,
    file_path: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnDownloadCompleteFn = &mut *(user_data as *mut OnDownloadCompleteFn);
        cb(
            code,
            const_ptr_to_string!(err_msg),
            const_ptr_to_string!(file_path),
        );
    });
}

/// Asynchronous HTTP/HTTPS file downloader (`mk_http_downloader`).
pub struct HttpDownloader(mk_http_downloader);

impl HttpDownloader {
    /// Creates a new HTTP/HTTPS downloader.
    pub fn new() -> Self {
        Self(unsafe { mk_http_downloader_create() })
    }

    /// Starts downloading `url` to `file_path`.
    ///
    /// The callback receives `(code, err_msg, file_path)`, where `code == 0` indicates success.
    pub fn start<F>(&self, url: &str, file_path: &str, cb: F)
    where
        F: FnMut(i32, String, String) + Send + Sync + 'static,
    {
        let url = const_str_to_ptr!(url);
        let file_path = const_str_to_ptr!(file_path);
        let cb: OnDownloadCompleteFn = Box::new(cb);
        unsafe {
            mk_http_downloader_start2(
                self.0,
                url.as_ptr(),
                file_path.as_ptr(),
                Some(on_download_complete),
                box_to_mut_void_ptr!(cb),
                Some(free_download_complete_cb),
            );
        }
    }
}

impl Default for HttpDownloader {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for HttpDownloader {
    fn drop(&mut self) {
        unsafe { mk_http_downloader_release(self.0) }
    }
}

unsafe impl Send for HttpDownloader {}
unsafe impl Sync for HttpDownloader {}

type OnHttpRequesterCompleteFn = Box<dyn FnMut(i32, String) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_http_requester_cb, OnHttpRequesterCompleteFn);

extern "C" fn on_http_requester_complete(
    user_data: *mut ::std::os::raw::c_void,
    code: ::std::os::raw::c_int,
    err_msg: *const ::std::os::raw::c_char,
) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnHttpRequesterCompleteFn =
            &mut *(user_data as *mut OnHttpRequesterCompleteFn);
        cb(code, const_ptr_to_string!(err_msg));
    });
}

/// Asynchronous HTTP/HTTPS client (`mk_http_requester`).
pub struct HttpRequester(mk_http_requester);

impl HttpRequester {
    /// Creates a new HTTP/HTTPS requester.
    pub fn new() -> Self {
        Self(unsafe { mk_http_requester_create() })
    }

    /// Resets request/response state so this requester can be reused.
    pub fn clear(&self) {
        unsafe { mk_http_requester_clear(self.0) }
    }

    /// Sets the HTTP method (e.g. `"GET"`, `"POST"`).
    pub fn set_method(&self, method: &str) {
        let method = const_str_to_ptr!(method);
        unsafe { mk_http_requester_set_method(self.0, method.as_ptr()) }
    }

    /// Replaces request headers with the given `(key, value)` pairs.
    pub fn set_headers(&self, headers: &[(&str, &str)]) {
        let mut cstrs = Vec::with_capacity(headers.len() * 2);
        for (k, v) in headers {
            cstrs.push(const_str_to_ptr!(*k));
            cstrs.push(const_str_to_ptr!(*v));
        }
        let mut ptrs: Vec<*const ::std::os::raw::c_char> =
            cstrs.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        unsafe { mk_http_requester_set_header(self.0, ptrs.as_mut_ptr()) }
    }

    /// Adds a single request header; if `force` is true, overwrites any existing value for `key`.
    pub fn add_header(&self, key: &str, value: &str, force: bool) {
        let key = const_str_to_ptr!(key);
        let value = const_str_to_ptr!(value);
        unsafe {
            mk_http_requester_add_header(self.0, key.as_ptr(), value.as_ptr(), force as i32);
        }
    }

    /// Sets the HTTP request body.
    pub fn set_body(&self, body: &HttpBody) {
        unsafe { mk_http_requester_set_body(self.0, body.inner()) }
    }

    /// Returns the response status string (e.g. `"200 OK"`) after a response is received.
    pub fn response_status(&self) -> String {
        unsafe { const_ptr_to_string!(mk_http_requester_get_response_status(self.0)) }
    }

    /// Returns a response header value by `key` after a response is received.
    pub fn response_header(&self, key: &str) -> String {
        let key = const_str_to_ptr!(key);
        unsafe { const_ptr_to_string!(mk_http_requester_get_response_header(self.0, key.as_ptr())) }
    }

    /// Returns a copy of the response body bytes after a response is received.
    pub fn response_body(&self) -> Vec<u8> {
        let mut len: usize = 0;
        unsafe {
            let ptr = mk_http_requester_get_response_body(self.0, &mut len);
            if ptr.is_null() || len == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(ptr as *const u8, len).to_vec()
            }
        }
    }

    /// Returns a [`Parser`] view over the received HTTP response.
    ///
    /// The returned parser is valid while this `HttpRequester` remains alive and is
    /// not cleared or restarted.
    pub fn response(&self) -> Parser<'_> {
        unsafe { Parser::from_raw(mk_http_requester_get_response(self.0)) }
    }

    /// Registers the completion callback `(code, err_msg)`, where `code == 0` means
    /// a complete HTTP response was received.
    pub fn on_complete<F>(&self, cb: F)
    where
        F: FnMut(i32, String) + Send + Sync + 'static,
    {
        let cb: OnHttpRequesterCompleteFn = Box::new(cb);
        unsafe {
            mk_http_requester_set_cb2(
                self.0,
                Some(on_http_requester_complete),
                box_to_mut_void_ptr!(cb),
                Some(free_http_requester_cb),
            );
        }
    }

    /// Starts the HTTP/HTTPS request to `url` with `timeout_second` (> 0).
    pub fn start(&self, url: &str, timeout_second: f32) {
        assert!(timeout_second > 0.0, "timeout_second must be positive");
        let url = const_str_to_ptr!(url);
        unsafe { mk_http_requester_start(self.0, url.as_ptr(), timeout_second) }
    }
}

impl Default for HttpRequester {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for HttpRequester {
    fn drop(&mut self) {
        unsafe { mk_http_requester_release(self.0) }
    }
}

unsafe impl Send for HttpRequester {}
unsafe impl Sync for HttpRequester {}
