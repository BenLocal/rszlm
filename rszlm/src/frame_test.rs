use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex,
};

use crate::{
    frame::{Frame, FrameMerger, FrameMergerType, H264Splitter},
    obj::CodecId,
    test_helpers::{init_zlm, H264_IDR, H264_PPS, H264_SPS},
};

#[test]
fn frame_copy_and_zero_copy() {
    init_zlm();

    let sps = Frame::new(CodecId::H264, 100, 120, H264_SPS);
    assert_eq!(sps.codec_id(), 0);
    assert_eq!(sps.codec_name().to_lowercase(), "h264");
    assert!(sps.is_video());
    assert_eq!(sps.dts(), 100);
    assert_eq!(sps.pts(), 120);
    assert_eq!(sps.data(), H264_SPS);
    assert_eq!(sps.data_prefix_size(), 4);
    assert!(sps.is_config());
    assert!(!sps.is_key());

    let shared: Arc<[u8]> = Arc::from(H264_IDR);
    let observer = Arc::clone(&shared);
    let idr = Frame::new_zero_copy(CodecId::H264, 200, 200, shared);
    assert_eq!(Arc::strong_count(&observer), 2);
    assert_eq!(idr.data(), H264_IDR);
    assert!(idr.is_key());
    assert!(!idr.is_config());
    let _flags = idr.flags();
    let idr_clone = idr.clone();
    assert_eq!(idr_clone.dts(), 200);
    drop(idr_clone);
    drop(idr);
    assert_eq!(Arc::strong_count(&observer), 1);
}

#[test]
fn frame_merger_merges_and_flushes() {
    init_zlm();

    let outputs = Arc::new(Mutex::new(Vec::<(u64, usize, bool)>::new()));
    let outputs_cb = Arc::clone(&outputs);
    let mut merger = FrameMerger::new(FrameMergerType::H264Prefix, move |dts, _pts, buf, key| {
        outputs_cb.lock().unwrap().push((dts, buf.len(), key));
    });

    merger.input(&Frame::new(CodecId::H264, 0, 0, H264_SPS));
    merger.input(&Frame::new(CodecId::H264, 0, 0, H264_PPS));
    merger.input(&Frame::new(CodecId::H264, 0, 0, H264_IDR));
    merger.input(&Frame::new(CodecId::H264, 40, 40, H264_IDR));
    merger.flush();

    let recorded = outputs.lock().unwrap();
    assert!(!recorded.is_empty());
    assert!(recorded.iter().any(|(_, len, key)| *len > 0 && *key));
    drop(recorded);

    // Verify `clear` resets any pending frames safely.
    merger.input(&Frame::new(CodecId::H264, 80, 80, H264_IDR));
    merger.clear();
}

#[test]
fn h264_splitter_splits_nalus() {
    init_zlm();

    let count = Arc::new(AtomicUsize::new(0));
    let saw_idr = Arc::new(AtomicBool::new(false));
    let count_cb = Arc::clone(&count);
    let saw_idr_cb = Arc::clone(&saw_idr);

    let mut splitter = H264Splitter::new(
        Box::new(move |nalu| {
            count_cb.fetch_add(1, Ordering::SeqCst);
            if nalu.len() >= 5 && (nalu[4] & 0x1f) == 5 {
                saw_idr_cb.store(true, Ordering::SeqCst);
            }
        }),
        false,
    );

    let mut stream = Vec::new();
    stream.extend_from_slice(H264_SPS);
    stream.extend_from_slice(H264_PPS);
    stream.extend_from_slice(H264_IDR);
    stream.extend_from_slice(H264_IDR);
    stream.extend_from_slice(H264_IDR);
    // Feed a trailing start code so the splitter detects the end of the third IDR NALU.
    stream.extend_from_slice(H264_IDR);
    splitter.input(&stream);
    drop(splitter);

    assert!(count.load(Ordering::SeqCst) >= 2);
    assert!(saw_idr.load(Ordering::SeqCst));
}
