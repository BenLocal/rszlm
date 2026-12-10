use std::{
    ffi::CString,
    sync::{LazyLock, Mutex},
};

use rszlm_sys::*;

use crate::{const_ptr_to_string, const_str_to_ptr};

pub struct EnvInitBuilder {
    config: mk_config,
    log_file_path: Option<CString>,
    ini: Option<CString>,
    ssl: Option<CString>,
    ssl_pwd: Option<CString>,
}

impl EnvInitBuilder {
    pub fn new() -> Self {
        Self {
            config: mk_config {
                thread_num: 0,
                log_level: 0,
                log_mask: LOG_CONSOLE as i32,
                log_file_path: std::ptr::null(),
                log_file_days: 0,
                ini_is_path: 0,
                ini: std::ptr::null(),
                ssl_is_path: 0,
                ssl: std::ptr::null(),
                ssl_pwd: std::ptr::null(),
            },
            log_file_path: None,
            ini: None,
            ssl: None,
            ssl_pwd: None,
        }
    }

    pub fn thread_num(mut self, thread_num: i32) -> Self {
        self.config.thread_num = thread_num;
        self
    }

    /// Sets the log level.
    ///
    /// - 0: Trace
    /// - 1: Debug
    /// - 2: Info
    /// - 3: Warn
    /// - 4: Error
    ///
    pub fn log_level(mut self, log_level: i32) -> Self {
        self.config.log_level = log_level;
        self
    }

    /// Sets the log output mask (`LOG_CONSOLE`, `LOG_FILE`, `LOG_CALLBACK`).
    ///
    /// - `1` (`LOG_CONSOLE`): console output
    /// - `2` (`LOG_FILE`): file output
    /// - `4` (`LOG_CALLBACK`): `on_log` event callback
    ///
    /// Example: combine all three with `1 | 2 | 4`.
    ///
    pub fn log_mask(mut self, log_mask: i32) -> Self {
        self.config.log_mask = log_mask;
        self
    }

    /// Directory path for log files (created automatically if missing).
    /// Defaults to NULL (file logging disabled).
    ///
    pub fn log_file_path(mut self, log_file_path: &str) -> Self {
        self.log_file_path = Some(const_str_to_ptr!(log_file_path));
        self
    }

    /// Number of days to retain log files.
    /// Defaults to 0 (file logging disabled).
    ///
    pub fn log_file_days(mut self, log_file_days: i32) -> Self {
        self.config.log_file_days = log_file_days;
        self
    }

    pub fn ini_is_path(mut self, ini_is_path: i32) -> Self {
        self.config.ini_is_path = ini_is_path;
        self
    }

    pub fn ini(mut self, ini_txt: &str) -> Self {
        self.ini = Some(const_str_to_ptr!(ini_txt));
        self
    }

    pub fn ini_by_file(mut self, path: &str) -> Self {
        self.ini = Some(const_str_to_ptr!(path));
        self.config.ini_is_path = 1;
        self
    }

    pub fn ssl_is_path(mut self, ssl_is_path: i32) -> Self {
        self.config.ssl_is_path = ssl_is_path;
        self
    }

    pub fn ssl(mut self, ssl: &str) -> Self {
        self.ssl = Some(const_str_to_ptr!(ssl));
        self
    }

    pub fn ssl_pwd(mut self, ssl_pwd: &str) -> Self {
        self.ssl_pwd = Some(const_str_to_ptr!(ssl_pwd));
        self
    }

    pub fn build(mut self) {
        self.config.log_file_path = self
            .log_file_path
            .as_ref()
            .map_or(std::ptr::null(), |s| s.as_ptr());
        self.config.ini = self.ini.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        self.config.ssl = self.ssl.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        self.config.ssl_pwd = self
            .ssl_pwd
            .as_ref()
            .map_or(std::ptr::null(), |s| s.as_ptr());
        unsafe { mk_env_init(&self.config as *const mk_config) }
    }
}

impl Default for EnvInitBuilder {
    fn default() -> Self {
        Self::new()
    }
}

static EVN_INI: LazyLock<Mutex<EnvIni>> = LazyLock::new(|| {
    Mutex::new(EnvIni {
        inner: unsafe { mk_ini_default() },
        owned: false,
    })
});

pub struct EnvIni {
    inner: mk_ini,
    owned: bool,
}

impl EnvIni {
    /// Creates a new ini configuration object.
    pub fn new() -> Self {
        Self {
            inner: unsafe { mk_ini_create() },
            owned: true,
        }
    }

    /// Returns the global default ini configuration (must not be released via `mk_ini_release`).
    pub fn global() -> &'static Mutex<EnvIni> {
        &EVN_INI
    }

    pub fn set_option(&self, key: &str, val: &str) {
        let val = const_str_to_ptr!(val);
        let key = const_str_to_ptr!(key);
        unsafe { mk_ini_set_option(self.inner, key.as_ptr(), val.as_ptr()) }
    }

    pub fn set_option_int(&self, key: &str, val: i32) {
        let key = const_str_to_ptr!(key);
        unsafe { mk_ini_set_option_int(self.inner, key.as_ptr(), val) }
    }

    pub fn get_option(&self, key: &str) -> String {
        let key = const_str_to_ptr!(key);
        unsafe { const_ptr_to_string!(mk_ini_get_option(self.inner, key.as_ptr())) }
    }

    pub fn remove_option(&self, key: &str) -> bool {
        let key = const_str_to_ptr!(key);
        unsafe { mk_ini_del_option(self.inner, key.as_ptr()) != 0 }
    }

    pub fn dump(&self) -> String {
        unsafe { crate::c_str_to_string_and_free(mk_ini_dump_string(self.inner)) }
    }

    /// Loads ini-formatted text (merging into the current configuration).
    pub fn load_string(&self, ini_text: &str) {
        let ini_text = const_str_to_ptr!(ini_text);
        unsafe { mk_ini_load_string(self.inner, ini_text.as_ptr()) }
    }

    /// Loads an ini file (merging into the current configuration).
    pub fn load_file(&self, path: &str) {
        let path = const_str_to_ptr!(path);
        unsafe { mk_ini_load_file(self.inner, path.as_ptr()) }
    }

    /// Writes the current configuration to a file.
    pub fn dump_file(&self, path: &str) {
        let path = const_str_to_ptr!(path);
        unsafe { mk_ini_dump_file(self.inner, path.as_ptr()) }
    }
}

impl Default for EnvIni {
    fn default() -> Self {
        Self::new()
    }
}

/// Sets a global configuration option (equivalent to updating the global ini).
pub fn set_global_option(key: &str, val: &str) {
    let key = const_str_to_ptr!(key);
    let val = const_str_to_ptr!(val);
    unsafe { mk_set_option(key.as_ptr(), val.as_ptr()) }
}

/// Reads a global configuration option.
pub fn get_global_option(key: &str) -> String {
    let key = const_str_to_ptr!(key);
    unsafe { const_ptr_to_string!(mk_get_option(key.as_ptr())) }
}

/// Sets log file rotation parameters (max file size in MB and max file count).
pub fn set_log(file_max_size_mb: i32, file_max_count: i32) {
    unsafe { mk_set_log(file_max_size_mb, file_max_count) }
}

type OnStatisticCallbackFn = Box<dyn FnMut(String) + Send + Sync + 'static>;

crate::free_boxed_cb!(free_statistic_cb, OnStatisticCallbackFn);

extern "C" fn on_get_statistic(user_data: *mut ::std::os::raw::c_void, ini: mk_ini) {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnStatisticCallbackFn = &mut *(user_data as *mut OnStatisticCallbackFn);
        cb(crate::c_str_to_string_and_free(mk_ini_dump_string(ini)));
    });
}

/// Queries server memory and object statistics, returned as an ini dump string via `cb` (may fire asynchronously).
pub fn get_statistic<T>(cb: T)
where
    T: FnMut(String) + Send + Sync + 'static,
{
    let cb: OnStatisticCallbackFn = Box::new(cb);
    unsafe {
        mk_get_statistic(
            Some(on_get_statistic),
            crate::box_to_mut_void_ptr!(cb),
            Some(free_statistic_cb),
        )
    }
}

impl Drop for EnvIni {
    fn drop(&mut self) {
        if self.owned && !self.inner.is_null() {
            unsafe { mk_ini_release(self.inner) }
        }
    }
}

impl AsRef<mk_ini> for EnvIni {
    fn as_ref(&self) -> &mk_ini {
        &self.inner
    }
}

unsafe impl Send for EnvIni {}
unsafe impl Sync for EnvIni {}
