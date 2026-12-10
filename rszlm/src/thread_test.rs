use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};

use crate::{
    test_helpers::init_zlm,
    thread::{EventThread, Semaphore, ThreadPool, ThreadPriority},
};

#[test]
fn event_thread_sync_and_async() {
    init_zlm();

    let pool_thread = EventThread::from_pool();
    let work_thread = EventThread::from_work_pool();

    let mut sync_ran = false;
    pool_thread.sync_do(|| {
        sync_ran = true;
    });
    assert!(sync_ran);

    let (tx, rx) = mpsc::channel();
    let tx_zero = tx.clone();
    work_thread.async_do(move || {
        let _ = tx.send("async_do");
    });
    pool_thread.async_do_delay(0, move || {
        let _ = tx_zero.send("delay_0");
    });

    let (tx_delay, rx_delay) = mpsc::channel();
    pool_thread.async_do_delay(20, move || {
        let _ = tx_delay.send("delay_20");
    });

    let mut seen = vec![
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
    ];
    seen.sort();
    assert_eq!(seen, vec!["async_do", "delay_0"]);
    assert_eq!(
        rx_delay.recv_timeout(Duration::from_secs(5)).unwrap(),
        "delay_20"
    );
}

#[test]
fn thread_pool_and_repeating_timer() {
    init_zlm();

    let pool = ThreadPool::new("rszlm_test", 1, ThreadPriority::Normal);
    let thread = pool.thread();

    let ticks = Arc::new(AtomicUsize::new(0));
    let ticks_cb = Arc::clone(&ticks);
    let (tx, rx) = mpsc::channel();

    let timer = thread.create_timer(10, move || {
        let n = ticks_cb.fetch_add(1, Ordering::SeqCst) + 1;
        if n >= 3 {
            let _ = tx.send(n);
            0
        } else {
            10
        }
    });

    let count = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for repeating timer");
    assert_eq!(count, 3);
    assert_eq!(ticks.load(Ordering::SeqCst), 3);
    drop(timer);
}

#[test]
fn semaphore_post_and_wait() {
    init_zlm();

    let sem = Arc::new(Semaphore::new());
    let sem_bg = Arc::clone(&sem);
    let handle = std::thread::spawn(move || {
        sem_bg.post(2);
    });

    sem.wait();
    sem.wait();
    handle.join().unwrap();
}
