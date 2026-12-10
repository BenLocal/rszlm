use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use crate::{
    frame::Frame,
    obj::{AudioCodecArgs, Buffer, CodecArgs, CodecId, HttpBody, Track, VideoCodecArgs},
    test_helpers::{init_zlm, H264_IDR, H264_PPS, H264_SPS},
};

#[test]
fn buffer_slice_clone_and_zero_copy_arc() {
    init_zlm();

    let buf = Buffer::from_slice(b"hello buffer");
    assert_eq!(buf.len(), 12);
    assert!(!buf.is_empty());
    assert_eq!(buf.data(), b"hello buffer");

    let cloned = buf.clone();
    assert_eq!(cloned.data(), b"hello buffer");

    let empty = Buffer::from_slice(b"");
    assert!(empty.is_empty());

    let shared: Arc<[u8]> = Arc::from(&b"zero copy"[..]);
    let weak_ref = Arc::clone(&shared);
    let zc = Buffer::from_arc(shared);
    assert_eq!(zc.data(), b"zero copy");
    assert_eq!(Arc::strong_count(&weak_ref), 2);
    drop(zc);
    assert_eq!(Arc::strong_count(&weak_ref), 1);
}

#[test]
fn http_body_variants() {
    init_zlm();

    let _s = HttpBody::from_string("{\"ok\":true}");
    let buf = Buffer::from_slice(b"raw body");
    let _b = HttpBody::from_buffer(&buf);

    let tmp_file = std::env::temp_dir().join(format!("rszlm_http_body_{}.txt", std::process::id()));
    std::fs::write(&tmp_file, b"upload content").unwrap();
    let path_str = tmp_file.to_str().unwrap();

    {
        let _f = HttpBody::from_file(path_str);
        let _mf = HttpBody::from_multi_form(&[("field", "value")], path_str);
    }

    let _ = std::fs::remove_file(&tmp_file);
}

#[test]
fn track_properties_and_delegate() {
    init_zlm();

    let video = Track::new(
        CodecId::H264,
        Some(CodecArgs::Video(VideoCodecArgs {
            width: 16,
            height: 16,
            fps: 25.0,
        })),
    );
    assert!(video.is_video());
    assert_eq!(video.get_codec_id(), 0);
    assert_eq!(video.get_codec_name().to_lowercase(), "h264");

    let audio = Track::new(
        CodecId::AAC,
        Some(CodecArgs::Audio(AudioCodecArgs {
            channels: 2,
            sample_rate: 44100,
        })),
    );
    assert!(!audio.is_video());
    assert_eq!(audio.audio_channel(), 2);
    assert_eq!(audio.audio_sample_rate(), 44100);

    let count = Arc::new(AtomicUsize::new(0));
    let count_cb = Arc::clone(&count);
    let tag = video.add_delegate(move |_frame| {
        count_cb.fetch_add(1, Ordering::SeqCst);
    });

    let video_clone = video.clone();
    video.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_SPS));
    video.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_PPS));
    video.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_IDR));

    assert!(video_clone.ready());
    assert_eq!(video_clone.video_width(), 16);
    assert_eq!(video_clone.video_height(), 16);
    assert!(video_clone.frames() >= 1);
    let before_del = count.load(Ordering::SeqCst);
    assert!(before_del >= 1);

    video.del_delegate(tag);
    video.input_frame(&Frame::new(CodecId::H264, 40, 40, H264_IDR));
    assert_eq!(count.load(Ordering::SeqCst), before_del);
}

#[test]
fn codec_id_into_i32() {
    init_zlm();

    let all = [
        CodecId::H264,
        CodecId::H265,
        CodecId::AAC,
        CodecId::G711A,
        CodecId::G711U,
        CodecId::Opus,
        CodecId::L16,
        CodecId::VP8,
        CodecId::VP9,
        CodecId::AV1,
        CodecId::JPEG,
    ];
    let codes: Vec<i32> = all.into_iter().map(Into::into).collect();
    assert_eq!(codes.len(), 11);
    assert_eq!(codes[0], 0);
    for (codec, raw) in all.into_iter().zip(codes) {
        assert_eq!(CodecId::try_from(raw), Ok(codec));
    }
    assert_eq!(CodecId::try_from(9999), Err(9999));

    let track = Track::new(CodecId::H264, None);
    assert_eq!(track.codec(), Some(CodecId::H264));
    let frame = Frame::new(CodecId::H264, 0, 0, H264_SPS);
    assert_eq!(frame.codec(), Some(CodecId::H264));
}

#[test]
fn async_boundary_send_assertions() {
    fn assert_send<T: Send>() {}
    assert_send::<crate::pusher::Pusher>();
    assert_send::<crate::server::RtpServer>();
    assert_send::<crate::recorder::FlvRecorder>();
    assert_send::<crate::httpclient::HttpRequester>();
    assert_send::<crate::obj::OwnedAuthInvoker>();
    assert_send::<crate::obj::OwnedHttpAccessPathInvoker>();
    assert_send::<crate::event::OwnedHttpResponseInvoker>();
    assert_send::<crate::event::OwnedPublishAuthInvoker>();
    assert_send::<crate::event::OwnedRtspAuthInvoker>();
    assert_send::<crate::event::OwnedRtspGetRealmInvoker>();
}
