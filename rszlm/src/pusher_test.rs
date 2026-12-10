use std::{sync::mpsc, time::Duration};

use crate::{
    media::Media,
    obj::CodecId,
    pusher::PusherBuilder,
    test_helpers::{init_zlm, H264_IDR, H264_PPS, H264_SPS},
    DEFAULT_VHOST,
};

#[test]
fn pusher_builder_from_registered_media() {
    init_zlm();

    let media =
        Media::new_with_default_vhost("test_pusher_app", "test_pusher_stream", 0.0, false, false);
    let (tx, rx) = mpsc::channel();
    media.on_regist(move |src, regist| {
        if regist && src.schema() == "rtsp" {
            let _ = tx.send(());
        }
    });

    assert!(media.init_video(CodecId::H264, 16, 16, 25.0, 0));
    media.init_complete();
    assert!(media.input_h264(H264_SPS, 0, 0));
    assert!(media.input_h264(H264_PPS, 0, 0));
    assert!(media.input_h264(H264_IDR, 0, 0));
    assert!(media.input_h264(H264_IDR, 40, 40));
    assert!(media.input_h264(H264_IDR, 80, 80));

    rx.recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for media source registration");

    let pusher = PusherBuilder::new()
        .schema("rtsp")
        .vhost(DEFAULT_VHOST)
        .app("test_pusher_app")
        .stream("test_pusher_stream")
        .build();
    pusher.set_options("rtp_type", "0");
    pusher.on_result(|_code, _msg| {});
    pusher.on_shutdown(|_code, _msg| {});
}
