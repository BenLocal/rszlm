use crate::{
    init::EnvIni,
    player::{Player, ProxyPlayerBuilder},
    test_helpers::init_zlm,
    DEFAULT_VHOST,
};

#[test]
fn proxy_player_builder_all_variants() {
    init_zlm();

    // 1. Default builder (mk_proxy_player_create).
    let p1 = ProxyPlayerBuilder::new()
        .vhost(DEFAULT_VHOST)
        .app("test_proxy_app")
        .stream("test_proxy_s1")
        .hls_enabled(false)
        .mp4_enabled(false)
        .add_option("rtp_type", "0")
        .build();
    p1.on_close(|_err, _what, _sys| {});
    p1.on_play_result(|_err, _what, _sys| {});
    assert_eq!(p1.total_reader_count(), 0);

    // 2. With retry_count (mk_proxy_player_create3).
    let p2 = ProxyPlayerBuilder::new()
        .vhost(DEFAULT_VHOST)
        .app("test_proxy_app")
        .stream("test_proxy_s2")
        .retry_count(0)
        .build();
    assert_eq!(p2.total_reader_count(), 0);

    // 3. With ini only (mk_proxy_player_create2).
    let ini = EnvIni::new();
    ini.set_option_int("protocol.enable_hls", 0);
    let p3 = ProxyPlayerBuilder::new()
        .vhost(DEFAULT_VHOST)
        .app("test_proxy_app")
        .stream("test_proxy_s3")
        .ini(ini)
        .build();
    assert_eq!(p3.total_reader_count(), 0);

    // 4. With ini + retry_count (mk_proxy_player_create4).
    let ini4 = EnvIni::new();
    let p4 = ProxyPlayerBuilder::new()
        .vhost(DEFAULT_VHOST)
        .app("test_proxy_app")
        .stream("test_proxy_s4")
        .ini(ini4)
        .retry_count(1)
        .build();
    assert_eq!(p4.total_reader_count(), 0);
}

#[test]
fn player_lifecycle_and_accessors() {
    init_zlm();

    let player = Player::new();
    player.set_option("rtp_type", "0");
    player.on_result(|_code, _msg, _tracks| {});
    player.on_shutdown(|_code, _msg, _tracks| {});

    assert_eq!(player.duration(), 0.0);
    assert_eq!(player.progress(), 0.0);
    assert_eq!(player.progress_pos(), 0);
    let _loss = player.loss_rate(0);
}
