use std::{sync::mpsc, time::Duration};

use crate::{
    frame::Frame,
    init::EnvIni,
    media::Media,
    obj::{CodecId, MediaSource},
    test_helpers::{init_zlm, H264_IDR, H264_PPS, H264_SPS},
    DEFAULT_VHOST,
};

#[test]
fn media_publish_owner_thread_and_source_find() {
    init_zlm();

    let media =
        Media::new_with_default_vhost("test_media_app", "test_media_stream", 0.0, false, false);

    let mut owner_ran = false;
    media.owner_thread().sync_do(|| {
        owner_ran = true;
    });
    assert!(owner_ran);

    media.on_close(|| {});
    media.on_seek(|_ms| true);
    media.on_pause(|_paused| true);
    media.on_speed(|_speed| true);

    let (tx, rx) = mpsc::channel();
    media.on_regist(move |src, regist| {
        if regist && src.schema() == "rtsp" {
            let _ = tx.send((src.vhost(), src.app(), src.stream()));
        }
    });

    assert!(media.init_video(CodecId::H264, 16, 16, 25.0, 0));
    media.init_complete();

    assert!(media.input_h264(H264_SPS, 0, 0));
    assert!(media.input_h264(H264_PPS, 0, 0));
    assert!(media.input_h264(H264_IDR, 0, 0));
    // Advance timestamp to flush the previous frame through RTSP/RTMP muxer `FrameMerger`s.
    assert!(media.input_h264(H264_IDR, 40, 40));
    assert!(media.input_h264(H264_IDR, 80, 80));

    let (vhost, app, stream) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for media source registration");
    assert_eq!(vhost, DEFAULT_VHOST);
    assert_eq!(app, "test_media_app");
    assert_eq!(stream, "test_media_stream");
    assert_eq!(media.total_reader_count(), 0);

    let mut found = false;
    MediaSource::find(
        "rtsp",
        DEFAULT_VHOST,
        "test_media_app",
        "test_media_stream",
        false,
        |opt_src| {
            let src = opt_src.expect("expected registered rtsp MediaSource");
            assert_eq!(src.schema(), "rtsp");
            assert_eq!(src.vhost(), DEFAULT_VHOST);
            assert_eq!(src.app(), "test_media_app");
            assert_eq!(src.stream(), "test_media_stream");
            assert_eq!(src.reader_count(), 0);
            assert_eq!(src.total_reader_count(), 0);
            assert!(src.track_count() >= 1);
            assert!(src.get_track(0).is_some());
            found = true;
        },
    );
    assert!(found);

    let mut seen_count = 0;
    MediaSource::for_each(
        |_src| {
            seen_count += 1;
        },
        Some("rtsp"),
        Some(DEFAULT_VHOST),
        Some("test_media_app"),
        Some("test_media_stream"),
    );
    assert_eq!(seen_count, 1);
}

#[test]
fn media_new_with_ini() {
    init_zlm();

    let ini = EnvIni::new();
    ini.set_option_int("protocol.enable_rtsp", 1);
    ini.set_option_int("protocol.enable_hls", 0);
    ini.set_option_int("protocol.enable_mp4", 0);

    let media = Media::new_with_ini(
        DEFAULT_VHOST,
        "test_media_ini_app",
        "test_media_ini_stream",
        0.0,
        &ini,
    );
    assert!(media.init_video(CodecId::H264, 16, 16, 25.0, 0));
    media.init_complete();
    assert!(media.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_SPS)));
    assert!(media.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_PPS)));
    assert!(media.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_IDR)));
}
