//! Event loop threads, thread pools, timers, and semaphores (`mk_thread.h`).

use std::marker::PhantomData;

use rszlm_sys::*;

use crate::{box_to_mut_void_ptr, const_str_to_ptr};

/// Thread scheduling priority passed to [`ThreadPool::new`].
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThreadPriority {
    Lowest = 0,
    Low = 1,
    #[default]
    Normal = 2,
    High = 3,
    Highest = 4,
}

type AsyncOnceFn = Option<Box<dyn FnOnce() + Send + 'static>>;

crate::free_boxed_cb!(free_async_once_cb, AsyncOnceFn);

extern "C" fn on_async_once(user_data: *mut ::std::os::raw::c_void) {
    crate::ffi_guard(|| unsafe {
        let slot: &mut AsyncOnceFn = &mut *(user_data as *mut AsyncOnceFn);
        if let Some(cb) = slot.take() {
            cb();
        }
    });
}

/// Handle to a ZLMediaKit `EventPoller` thread.
///
/// The lifetime `'a` ties borrowed handles (e.g. from a [`ThreadPool`],
/// [`TcpSession`](crate::tcp::TcpSession), or [`Media`](crate::media::Media)) to
/// their owner; pool-backed handles have `'static` lifetime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EventThread<'a> {
    inner: mk_thread,
    _marker: PhantomData<&'a ()>,
}

impl<'a> EventThread<'a> {
    /// Wraps a raw `mk_thread` pointer.
    ///
    /// # Safety
    /// `inner` must be a valid non-null `mk_thread` pointer for lifetime `'a`.
    pub(crate) unsafe fn from_raw(inner: mk_thread) -> Self {
        Self {
            inner,
            _marker: PhantomData,
        }
    }

    /// Picks an event thread from the global event poller pool using load balancing
    /// (returns the current thread if already running inside one).
    pub fn from_pool() -> EventThread<'static> {
        EventThread {
            inner: unsafe { mk_thread_from_pool() },
            _marker: PhantomData,
        }
    }

    /// Picks a thread from the global background work thread pool (lower priority,
    /// suitable for short blocking tasks such as DNS or MP4 demuxing).
    pub fn from_work_pool() -> EventThread<'static> {
        EventThread {
            inner: unsafe { mk_thread_from_pool_work() },
            _marker: PhantomData,
        }
    }

    /// Schedules `f` to run asynchronously on this event thread.
    pub fn async_do<F>(&self, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let boxed: AsyncOnceFn = Some(Box::new(f));
        unsafe {
            mk_async_do2(
                self.inner,
                Some(on_async_once),
                box_to_mut_void_ptr!(boxed),
                Some(free_async_once_cb),
            );
        }
    }

    /// Schedules `f` to run on this event thread after `delay_ms` milliseconds.
    ///
    /// When `delay_ms == 0`, falls back to [`async_do`](EventThread::async_do) because
    /// ZLMediaKit's `mk_async_do_delay2` asserts a non-zero delay.
    pub fn async_do_delay<F>(&self, delay_ms: usize, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        if delay_ms == 0 {
            self.async_do(f);
            return;
        }
        let boxed: AsyncOnceFn = Some(Box::new(f));
        unsafe {
            mk_async_do_delay2(
                self.inner,
                delay_ms,
                Some(on_async_once),
                box_to_mut_void_ptr!(boxed),
                Some(free_async_once_cb),
            );
        }
    }

    /// Executes `f` synchronously on this event thread, blocking the caller until
    /// it completes.
    pub fn sync_do<F>(&self, f: F)
    where
        F: FnOnce() + Send,
    {
        extern "C" fn on_sync<F: FnOnce()>(user_data: *mut ::std::os::raw::c_void) {
            crate::ffi_guard(|| unsafe {
                let slot = &mut *(user_data as *mut Option<F>);
                if let Some(cb) = slot.take() {
                    cb();
                }
            });
        }

        let mut slot = Some(f);
        unsafe {
            mk_sync_do(
                self.inner,
                Some(on_sync::<F>),
                &mut slot as *mut _ as *mut ::std::os::raw::c_void,
            );
        }
    }

    /// Creates a timer bound to this event thread.
    ///
    /// The callback returns the next delay in milliseconds, or `0` to stop repeating.
    pub fn create_timer<F>(&self, delay_ms: u64, cb: F) -> Timer
    where
        F: FnMut() -> u64 + Send + Sync + 'static,
    {
        Timer::new(self, delay_ms, cb)
    }
}

unsafe impl Send for EventThread<'_> {}
unsafe impl Sync for EventThread<'_> {}

/// Dedicated ZLMediaKit worker thread pool (`mk_thread_pool`).
pub struct ThreadPool(mk_thread_pool);

impl ThreadPool {
    /// Creates a thread pool with `name`, `thread_num` threads (`0` = CPU count),
    /// and scheduling `priority`.
    pub fn new(name: &str, thread_num: usize, priority: ThreadPriority) -> Self {
        let name = const_str_to_ptr!(name);
        Self(unsafe { mk_thread_pool_create(name.as_ptr(), thread_num, priority as i32) })
    }

    /// Picks a thread from this pool.
    pub fn thread(&self) -> EventThread<'_> {
        unsafe { EventThread::from_raw(mk_thread_from_thread_pool(self.0)) }
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        unsafe {
            mk_thread_pool_release(self.0);
        }
    }
}

unsafe impl Send for ThreadPool {}
unsafe impl Sync for ThreadPool {}

type OnTimerCallbackFn = Box<dyn FnMut() -> u64 + Send + Sync + 'static>;

crate::free_boxed_cb!(free_timer_cb, OnTimerCallbackFn);

extern "C" fn on_timer_fire(user_data: *mut ::std::os::raw::c_void) -> u64 {
    crate::ffi_guard(|| unsafe {
        let cb: &mut OnTimerCallbackFn = &mut *(user_data as *mut OnTimerCallbackFn);
        cb()
    })
}

/// Repeating or one-shot timer scheduled on an [`EventThread`] (`mk_timer`).
///
/// Dropping the timer cancels and destroys it.
pub struct Timer(mk_timer);

impl Timer {
    /// Starts a timer on `thread` that fires after `delay_ms` milliseconds.
    ///
    /// Return the next delay in milliseconds from `cb`, or `0` to stop repeating.
    pub fn new<F>(thread: &EventThread<'_>, delay_ms: u64, cb: F) -> Self
    where
        F: FnMut() -> u64 + Send + Sync + 'static,
    {
        let cb: OnTimerCallbackFn = Box::new(cb);
        Self(unsafe {
            mk_timer_create2(
                thread.inner,
                delay_ms,
                Some(on_timer_fire),
                box_to_mut_void_ptr!(cb),
                Some(free_timer_cb),
            )
        })
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        unsafe { mk_timer_release(self.0) }
    }
}

unsafe impl Send for Timer {}
unsafe impl Sync for Timer {}

/// Counting semaphore (`mk_sem`).
pub struct Semaphore(mk_sem);

impl Semaphore {
    /// Creates a new semaphore initialized to 0.
    pub fn new() -> Self {
        Self(unsafe { mk_sem_create() })
    }

    /// Increments the semaphore count by `n`.
    pub fn post(&self, n: usize) {
        unsafe { mk_sem_post(self.0, n) }
    }

    /// Decrements the semaphore count by 1, blocking if the count is 0.
    pub fn wait(&self) {
        unsafe { mk_sem_wait(self.0) }
    }
}

impl Default for Semaphore {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Semaphore {
    fn drop(&mut self) {
        unsafe { mk_sem_release(self.0) }
    }
}

unsafe impl Send for Semaphore {}
unsafe impl Sync for Semaphore {}
