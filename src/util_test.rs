use std::path::Path;

use crate::{
    test_helpers::init_zlm,
    util::{current_millisecond, current_time_string, exe_dir, exe_path, hex_dump, log_printf},
};

#[test]
fn exe_path_and_dir() {
    init_zlm();

    let path = exe_path();
    assert!(!path.is_empty());
    assert!(Path::new(&path).exists());

    let dir = exe_dir(None);
    assert!(!dir.is_empty());

    let probe = exe_dir(Some("probe.txt"));
    assert!(probe.ends_with("probe.txt"));
}

#[test]
fn timestamps_and_time_string() {
    init_zlm();

    let t1 = current_millisecond();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let t2 = current_millisecond();
    assert!(t2 >= t1);

    let date = current_time_string("%Y-%m-%d");
    assert_eq!(date.len(), 10);
    assert_eq!(date.as_bytes()[4], b'-');
    assert_eq!(date.as_bytes()[7], b'-');
}

#[test]
fn hex_dump_empty_and_payload() {
    init_zlm();

    assert_eq!(hex_dump(&[]), "");
    let dump = hex_dump(b"ABCD");
    assert!(dump.contains("41"));
    assert!(dump.contains("ABCD"));
}

#[test]
fn log_printf_handles_format_specifiers() {
    init_zlm();

    // Passing literal `%s %d %n` must not be interpreted as printf format specifiers,
    // and interior NUL bytes must truncate cleanly instead of panicking.
    log_printf(2, file!(), "util_test", line!() as i32, "safe %s %d %n");
    log_printf(2, file!(), "util_test", line!() as i32, "before\0after");
}
