use std::{
    net::{TcpListener, UdpSocket},
    sync::Mutex,
};

use crate::{
    server::{
        rtp_get_info, rtp_pause_check, rtp_resume_check, RtpServer, RtpServerBuilder,
        RtpServerTcpMode,
    },
    test_helpers::init_zlm,
};

static RTP_LOCK: Mutex<()> = Mutex::new(());

fn find_free_even_port() -> u16 {
    let start = 36000 + ((std::process::id() as u16) % 1000) * 2;
    let bind_addr = if TcpListener::bind(("::", 0)).is_ok() {
        "::"
    } else {
        "0.0.0.0"
    };
    for p in (start..=60000).step_by(2) {
        if let (Ok(u0), Ok(u1), Ok(t)) = (
            UdpSocket::bind((bind_addr, p)),
            UdpSocket::bind((bind_addr, p + 1)),
            TcpListener::bind((bind_addr, p)),
        ) {
            drop((u0, u1, t));
            return p;
        }
    }
    panic!("no free even port pair found in {start}..=60000");
}

#[test]
fn rtp_server_builder_and_info() {
    init_zlm();
    let _guard = RTP_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // Pick a free even port explicitly to avoid upstream ZLMediaKit's `makeSockPair`
    // async-close race when `port == 0` is combined with `RtpServerTcpMode::Passive`.
    let port = find_free_even_port();
    let server = RtpServerBuilder::new("test_rtp_builder_stream")
        .port(port)
        .tcp_mode(RtpServerTcpMode::Passive)
        .app("rtp")
        .multiplex(false)
        .build();
    assert_eq!(server.bind_port(), port);

    server.update_ssrc(10001);
    server.on_detach(|| {});

    let missing = rtp_get_info("rtp", "nonexistent_rszlm_stream")
        .expect("rtp_get_info should invoke callback synchronously");
    assert!(!missing.exist);

    rtp_pause_check("rtp", "nonexistent_rszlm_stream");
    rtp_resume_check("rtp", "nonexistent_rszlm_stream");
}

#[test]
fn rtp_server_udp_new() {
    init_zlm();
    let _guard = RTP_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let server = RtpServer::new(0, RtpServerTcpMode::Disabled, "test_rtp_udp_stream");
    assert!(server.bind_port() > 0);
}

#[test]
fn http_server_start_returns_bound_port() {
    init_zlm();
    let _guard = crate::test_helpers::EVENT_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let port = crate::server::http_server_start(0, false);
    assert!(port > 0);
}
