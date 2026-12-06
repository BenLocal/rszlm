use crate::{
    recorder::{recorder_start_task, FlvRecorder, Recorder},
    test_helpers::init_zlm,
    DEFAULT_VHOST,
};

#[test]
fn recorder_queries_and_flv_recorder() {
    init_zlm();

    assert!(!Recorder::is_recording(
        0,
        DEFAULT_VHOST,
        "nonexistent_app",
        "nonexistent_stream"
    ));
    assert!(!Recorder::is_recording(
        1,
        DEFAULT_VHOST,
        "nonexistent_app",
        "nonexistent_stream"
    ));
    assert!(!recorder_start_task(
        DEFAULT_VHOST,
        "nonexistent_app",
        "nonexistent_stream",
        "nonexistent.mp4",
        1000,
        1000
    ));

    let _flv = FlvRecorder::new();
}
