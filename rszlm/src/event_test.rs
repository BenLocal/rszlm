use std::{sync::mpsc, time::Duration};

use crate::{
    event::{MediaChangedMessage, EVENTS},
    media::Media,
    obj::CodecId,
    test_helpers::{init_zlm, EVENT_LOCK, H264_IDR, H264_PPS, H264_SPS},
    util::log_printf,
};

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

    EVENTS.write().unwrap().clear_all();
}

#[test]
fn on_media_changed_snapshot_and_clear_all() {
    init_zlm();
    let _guard = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let (tx, rx) = mpsc::channel();
    EVENTS.write().unwrap().on_media_changed(move |msg| {
        if let MediaChangedMessage::Regist(src) = msg {
            if src.stream() == "test_snap_stream" && src.schema() == "rtsp" {
                let _ = tx.send(src.to_snapshot());
            }
        }
    });

    let media =
        Media::new_with_default_vhost("test_snap_app", "test_snap_stream", 0.0, false, false);
    assert!(media.init_video(CodecId::H264, 16, 16, 25.0, 0));
    media.init_complete();
    assert!(media.input_h264(H264_SPS, 0, 0));
    assert!(media.input_h264(H264_PPS, 0, 0));
    assert!(media.input_h264(H264_IDR, 0, 0));
    assert!(media.input_h264(H264_IDR, 40, 40));

    let snap = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for snapshot");
    assert_eq!(snap.app, "test_snap_app");
    assert_eq!(snap.stream, "test_snap_stream");
    assert!(!snap.origin_type_str.is_empty());

    drop(media);
    EVENTS.write().unwrap().clear_all();
}

#[test]
fn on_media_play_with_invoker_registration() {
    init_zlm();
    let _guard = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let mut events = EVENTS.write().unwrap();
    events.on_media_play_with_invoker(|msg| {
        let _info = msg.url_info.to_snapshot();
        let _sender = msg.sender.to_snapshot();
        msg.invoker.to_owned().allow();
    });
    events.clear_media_play();
    events.clear_all();
}
