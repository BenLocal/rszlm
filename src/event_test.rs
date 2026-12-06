use std::{
    sync::{mpsc, Mutex},
    time::Duration,
};

use crate::{
    event::{MediaChangedMessage, EVENTS},
    media::Media,
    obj::CodecId,
    test_helpers::{init_zlm, H264_IDR, H264_PPS, H264_SPS},
    util::log_printf,
};

// Serialize tests mutating the global `EVENTS` hub.
static EVENT_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn on_log_receives_log_printf() {
    init_zlm();
    let _guard = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let (tx, rx) = mpsc::channel();
    EVENTS.write().unwrap().on_log(move |msg| {
        if msg.message.contains("rszlm_event_log_probe") {
            let _ = tx.send(msg.message);
        }
    });

    log_printf(
        2,
        file!(),
        "event_test",
        line!() as i32,
        "rszlm_event_log_probe",
    );

    let logged = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for on_log callback");
    assert!(logged.contains("rszlm_event_log_probe"));
}

#[test]
fn on_media_changed_regist_and_unregist() {
    init_zlm();
    let _guard = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let (reg_tx, reg_rx) = mpsc::channel();
    let (unreg_tx, unreg_rx) = mpsc::channel();

    EVENTS
        .write()
        .unwrap()
        .on_media_changed(move |msg| match msg {
            MediaChangedMessage::Regist(src) => {
                if src.stream() == "test_event_stream" && src.schema() == "rtsp" {
                    let _ = reg_tx.send(src.stream());
                }
            }
            MediaChangedMessage::UnRegist(src) => {
                if src.stream() == "test_event_stream" && src.schema() == "rtsp" {
                    let _ = unreg_tx.send(src.stream());
                }
            }
        });

    let media =
        Media::new_with_default_vhost("test_event_app", "test_event_stream", 0.0, false, false);
    assert!(media.init_video(CodecId::H264, 16, 16, 25.0, 0));
    media.init_complete();
    assert!(media.input_h264(H264_SPS, 0, 0));
    assert!(media.input_h264(H264_PPS, 0, 0));
    assert!(media.input_h264(H264_IDR, 0, 0));
    assert!(media.input_h264(H264_IDR, 40, 40));
    assert!(media.input_h264(H264_IDR, 80, 80));

    let registered = reg_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for media Regist event");
    assert_eq!(registered, "test_event_stream");

    drop(media);

    let unregistered = unreg_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for media UnRegist event");
    assert_eq!(unregistered, "test_event_stream");
}
