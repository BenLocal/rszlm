pub mod action;
pub mod async_api;
pub mod event;

pub use event::{AsyncEventOptions, EventAsyncExt, EventRegistrationError};

pub use rszlm;

#[cfg(test)]
pub(crate) mod test_helpers {
    use std::sync::{Mutex, Once, OnceLock};

    pub(crate) static EVENT_LOCK: Mutex<()> = Mutex::new(());
    const TEST_THREAD_NUM: usize = 2;
    const LOG_CONSOLE: i32 = 1;
    const LOG_CALLBACK: i32 = 4;

    static INIT: Once = Once::new();
    static POOL_THREADS: OnceLock<Vec<rszlm::thread::EventThread<'static>>> = OnceLock::new();

    fn collect_pool_threads(
        fetch: fn() -> rszlm::thread::EventThread<'static>,
        expected: usize,
    ) -> Vec<rszlm::thread::EventThread<'static>> {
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
        rszlm::server::stop_all_server();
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
            rszlm::init::EnvInitBuilder::new()
                .thread_num(TEST_THREAD_NUM as i32)
                .log_level(2)
                .log_mask(LOG_CONSOLE | LOG_CALLBACK)
                .build();
            // Eagerly construct EventPollerPool/WorkThreadPool Meyer's singletons before
            // registering `atexit` so LIFO teardown stops global servers while pollers are alive.
            let mut all_threads =
                collect_pool_threads(rszlm::thread::EventThread::from_pool, TEST_THREAD_NUM);
            all_threads.extend(collect_pool_threads(
                rszlm::thread::EventThread::from_work_pool,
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

#[cfg(test)]
mod async_test;
