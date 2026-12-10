use std::{sync::mpsc, time::Duration};

use crate::{
    init::{get_global_option, get_statistic, set_global_option, set_log, EnvIni},
    test_helpers::init_zlm,
};

#[test]
fn env_ini_crud_load_and_dump() {
    init_zlm();

    let ini = EnvIni::new();
    ini.set_option("section.str_key", "hello");
    ini.set_option_int("section.int_key", 42);
    assert_eq!(ini.get_option("section.str_key"), "hello");
    assert_eq!(ini.get_option("section.int_key"), "42");
    assert_eq!(ini.get_option("section.missing"), "");

    let dumped = ini.dump();
    assert!(dumped.contains("str_key=hello"));
    assert!(dumped.contains("int_key=42"));

    assert!(ini.remove_option("section.str_key"));
    assert!(!ini.remove_option("section.str_key"));
    assert_eq!(ini.get_option("section.str_key"), "");

    ini.load_string("[extra]\nflag=1\n");
    assert_eq!(ini.get_option("extra.flag"), "1");

    let tmp_path = std::env::temp_dir().join(format!("rszlm_ini_{}.ini", std::process::id()));
    let path_str = tmp_path.to_str().unwrap();
    ini.dump_file(path_str);

    let loaded = EnvIni::new();
    loaded.load_file(path_str);
    assert_eq!(loaded.get_option("section.int_key"), "42");
    assert_eq!(loaded.get_option("extra.flag"), "1");

    let _ = std::fs::remove_file(&tmp_path);

    // Interior NUL bytes must not panic, and dropping a swapped-in EnvIni must leave
    // the non-owning global singleton intact.
    ini.set_option("nul.key\0extra", "val\0ignored");
    assert_eq!(ini.get_option("nul.key"), "val");
    {
        let mut global = EnvIni::global().lock().unwrap();
        let saved = std::mem::take(&mut *global);
        let restored = std::mem::replace(&mut *global, saved);
        drop(restored);
    }
    assert!(!EnvIni::global().lock().unwrap().dump().is_empty());
}

#[test]
fn global_option_and_set_log() {
    init_zlm();

    // `mk_set_option` only updates existing keys in ZLMediaKit's global ini.
    let prev = get_global_option("http.charSet");
    set_global_option("http.charSet", "utf-8");
    assert_eq!(get_global_option("http.charSet"), "utf-8");
    if !prev.is_empty() {
        set_global_option("http.charSet", &prev);
    }
    set_log(64, 5);
}

#[test]
fn get_statistic_returns_dump() {
    init_zlm();

    let (tx, rx) = mpsc::channel();
    get_statistic(move |dump| {
        let _ = tx.send(dump);
    });

    let dump = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for get_statistic callback");
    assert!(!dump.is_empty());
}

#[test]
fn env_init_builder_owns_cstrings_cleanly() {
    let builder = crate::init::EnvInitBuilder::new()
        .thread_num(2)
        .log_level(2)
        .log_mask(1)
        .log_file_path("/tmp/rszlm_unused_log_dir")
        .log_file_days(1)
        .ini("[general]\nmediaServerId=rszlm\n")
        .ssl("/tmp/unused.pem")
        .ssl_pwd("secret");
    drop(builder);
}
