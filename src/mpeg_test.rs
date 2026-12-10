use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};

use crate::{
    frame::Frame,
    mpeg::{MpegMuxer, PsDecoder},
    obj::{CodecArgs, CodecId, Track, VideoCodecArgs},
    test_helpers::{init_zlm, H264_IDR, H264_PPS, H264_SPS},
};

#[test]
fn ps_muxer_and_ps_decoder_roundtrip() {
    init_zlm();

    let stream_events = Arc::new(AtomicUsize::new(0));
    let decoded_frames = Arc::new(AtomicUsize::new(0));
    let stream_events_cb = Arc::clone(&stream_events);
    let decoded_frames_cb = Arc::clone(&decoded_frames);

    let mut decoder = PsDecoder::with_stream_callback(
        move |_stream, _codec_id, _ext, _finish| {
            stream_events_cb.fetch_add(1, Ordering::SeqCst);
        },
        move |_stream, _codec_id, _flags, _pts, _dts, data| {
            if !data.is_empty() {
                decoded_frames_cb.fetch_add(1, Ordering::SeqCst);
            }
        },
    );
    // Empty input must be a safe no-op.
    decoder.input(&[]);

    let ps_chunks = Arc::new(Mutex::new(Vec::<(Vec<u8>, bool)>::new()));
    let ps_chunks_cb = Arc::clone(&ps_chunks);

    let track = Track::new(
        CodecId::H264,
        Some(CodecArgs::Video(VideoCodecArgs {
            width: 16,
            height: 16,
            fps: 25.0,
        })),
    );

    let mut muxer = MpegMuxer::new(true, move |data, _ts, key_pos| {
        ps_chunks_cb.lock().unwrap().push((data.to_vec(), key_pos));
    });
    muxer.init_track(&track);
    muxer.init_complete();

    assert!(muxer.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_SPS)));
    assert!(muxer.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_PPS)));
    assert!(muxer.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_IDR)));
    assert!(muxer.input_frame(&Frame::new(CodecId::H264, 40, 40, H264_IDR)));
    assert!(muxer.input_frame(&Frame::new(CodecId::H264, 80, 80, H264_IDR)));
    // Dropping the muxer flushes the last buffered frame before we inspect `ps_chunks`.
    drop(muxer);

    let chunks = ps_chunks.lock().unwrap();
    assert!(!chunks.is_empty());
    assert!(chunks.iter().any(|(_, key_pos)| *key_pos));

    for (chunk, _) in chunks.iter() {
        decoder.input(chunk);
    }

    assert!(stream_events.load(Ordering::SeqCst) >= 1);
    assert!(decoded_frames.load(Ordering::SeqCst) >= 1);

    // Also ensure frame-only PsDecoder::new constructs and drops cleanly.
    let _simple = PsDecoder::new(|_stream, _codec_id, _flags, _pts, _dts, _data| {});
}

#[test]
fn ts_muxer_emits_ts_packets() {
    init_zlm();

    let ts_bytes = Arc::new(Mutex::new(Vec::<u8>::new()));
    let ts_bytes_cb = Arc::clone(&ts_bytes);

    let track = Track::new(
        CodecId::H264,
        Some(CodecArgs::Video(VideoCodecArgs {
            width: 16,
            height: 16,
            fps: 25.0,
        })),
    );

    let mut muxer = MpegMuxer::new(false, move |data, _ts, _key_pos| {
        ts_bytes_cb.lock().unwrap().extend_from_slice(data);
    });
    muxer.init_track(&track);
    muxer.init_complete();

    muxer.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_SPS));
    muxer.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_PPS));
    muxer.input_frame(&Frame::new(CodecId::H264, 0, 0, H264_IDR));
    muxer.input_frame(&Frame::new(CodecId::H264, 40, 40, H264_IDR));
    drop(muxer);

    let bytes = ts_bytes.lock().unwrap();
    assert!(!bytes.is_empty());
    assert_eq!(bytes[0], 0x47);
}
