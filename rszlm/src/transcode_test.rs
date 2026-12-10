use std::sync::{Arc, Mutex};

use crate::{
    frame::Frame,
    obj::{CodecArgs, CodecId, Track, VideoCodecArgs},
    test_helpers::{init_zlm, H264_IDR, H264_PPS, H264_SPS},
    transcode::{Decoder, FramePix, SwsScale},
};

#[test]
fn decoder_and_swscale_decode_h264() {
    init_zlm();

    let track = Track::new(
        CodecId::H264,
        Some(CodecArgs::Video(VideoCodecArgs {
            width: 16,
            height: 16,
            fps: 25.0,
        })),
    );
    track.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_SPS));
    track.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_PPS));
    track.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_IDR));

    // Force software decoding so headless VMs do not pick a hardware decoder stub (e.g. h264_qsv).
    let mut decoder =
        Decoder::software(&track, 1).expect("expected software H264 decoder to initialize");
    assert!(!decoder.av_codec_context().is_null());
    decoder.set_max_async_frame_size(16);
    decoder.set_flush_on_drop(true);

    let decoded = Arc::new(Mutex::new(Vec::<FramePix>::new()));
    let decoded_cb = Arc::clone(&decoded);
    decoder.on_decode(move |pix| {
        decoded_cb.lock().unwrap().push(pix);
    });

    // `FFmpegDecoder` does not populate `AVCodecContext::extradata` from `Track`,
    // so feed SPS + PPS inline with the IDR access unit.
    let mut au = Vec::with_capacity(H264_SPS.len() + H264_PPS.len() + H264_IDR.len());
    au.extend_from_slice(H264_SPS);
    au.extend_from_slice(H264_PPS);
    au.extend_from_slice(H264_IDR);
    decoder.decode(&Frame::new(CodecId::H264, 0, 0, &au), false, false);
    decoder.decode(&Frame::new(CodecId::H264, 40, 40, &au), false, false);
    // Dropping with `flush_on_drop = true` flushes any delayed frames from FFmpeg.
    drop(decoder);

    let frames = decoded.lock().unwrap();
    assert!(!frames.is_empty(), "expected at least one decoded FramePix");
    let first = &frames[0];
    assert_eq!(first.width(), 16);
    assert_eq!(first.height(), 16);
    assert!(first.plane_data(99).is_null());
    assert_eq!(first.line_size(99), 0);

    // AV_PIX_FMT_BGR24 == 3
    let sws = SwsScale::new(3, 0, 0);
    let bgr = sws
        .convert(first)
        .expect("expected SwsScale BGR24 conversion");
    assert_eq!(bgr.width(), 16);
    assert_eq!(bgr.height(), 16);
    assert_eq!(bgr.format(), 3);

    assert!(Decoder::with_codec_preference(&track, 1, &["h264"]).is_some());
    assert!(Decoder::new(&track, 1).is_some());
}
