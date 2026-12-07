use std::{sync::mpsc, time::Duration};

use crate::{
    tcp::{tcp_server_start, TcpClientBuilder, TcpType, TCP_SERVER_EVENTS},
    test_helpers::init_zlm,
};

#[test]
fn tcp_server_and_client_echo_roundtrip() {
    init_zlm();

    let (srv_tx, srv_rx) = mpsc::channel();
    {
        let mut events = TCP_SERVER_EVENTS.write().unwrap();
        events.on_create(move |_port, session| {
            session.set_user_data(77u32);
            session.set_user_data(88u32);
            let stored = session.with_user_data::<u32, u32>(|v| *v);
            assert_eq!(stored, Some(88));

            let _sock = session.sock_info();
            let _thread = session.thread();
        });
        events.on_data(move |_port, session, buffer| {
            let session_ref = session.to_ref();
            let _same = session_ref.session();
            let _ = srv_tx.send(buffer.data().to_vec());
            session.send_buffer_safe(&buffer);
        });
        events.on_manager(|_port, _session| {});
        events.on_disconnect(|_port, _session, _code, _msg| {});
    }

    let port = tcp_server_start(0, TcpType::Tcp);
    assert!(port > 0);

    let (conn_tx, conn_rx) = mpsc::channel();
    let (echo_tx, echo_rx) = mpsc::channel();

    let client = TcpClientBuilder::new(TcpType::Tcp)
        .on_connect(move |handle, code, err_msg| {
            assert_eq!(code, 0, "tcp client connect failed: {err_msg}");
            // Sending an empty slice must be a safe no-op.
            handle.send(&[]);
            handle.send(b"hello rszlm tcp");
            let _ = conn_tx.send(handle.sock_info().peer_port());
        })
        .on_data(move |_handle, buffer| {
            let _ = echo_tx.send(buffer.data().to_vec());
        })
        .on_disconnect(|_handle, _code, _msg| {})
        .build();

    client.set_user_data("client_tag".to_string());
    assert_eq!(
        client.with_user_data::<String, String>(|s| s.clone()),
        Some("client_tag".to_string())
    );
    let _thread = client.thread();

    client.connect("127.0.0.1", port, 5.0);

    let connected_port = conn_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for tcp client connect");
    assert_eq!(connected_port, port);

    let server_seen = srv_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for tcp server data");
    assert_eq!(server_seen, b"hello rszlm tcp");

    let echoed = echo_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for tcp client echo");
    assert_eq!(echoed, b"hello rszlm tcp");
}
