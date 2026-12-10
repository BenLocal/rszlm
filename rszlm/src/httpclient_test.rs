use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener},
    sync::mpsc,
    thread,
    time::Duration,
};

use crate::{
    httpclient::{HttpDownloader, HttpRequester},
    test_helpers::init_zlm,
};

fn spawn_single_http_server(body: &'static [u8]) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = [0u8; 4096];
            let mut total = 0;
            while total < req_buf.len() {
                match stream.read(&mut req_buf[total..]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        total += n;
                        if req_buf[..total].windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                }
            }
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-Test: rszlm\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Write);
        }
    });
    (port, handle)
}

#[test]
fn http_requester_local_get() {
    init_zlm();

    const BODY: &[u8] = b"hello http requester";
    let (port, srv) = spawn_single_http_server(BODY);
    let url = format!("http://127.0.0.1:{port}/test");

    let mut requester = HttpRequester::new();
    requester.set_method("GET");
    requester.set_headers(&[("X-Req", "1")]);
    requester.add_header("X-Extra", "2", true);

    let (tx, rx) = mpsc::channel();
    requester.on_complete(move |code, err_msg| {
        let _ = tx.send((code, err_msg));
    });
    requester.start(&url, 5.0);

    let (code, err_msg) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for HttpRequester");
    assert_eq!(code, 0, "HttpRequester error: {err_msg}");
    assert!(requester.response_status().contains("200"));
    assert_eq!(requester.response_header("X-Test"), "rszlm");
    assert_eq!(requester.response_body(), BODY);
    assert_eq!(requester.response().body(), "hello http requester");
    assert_eq!(
        requester
            .response()
            .headers()
            .get("X-Test")
            .map(String::as_str),
        Some("rszlm")
    );

    requester.clear();
    let _ = srv.join();
}

#[test]
fn http_downloader_local_file() {
    init_zlm();

    const BODY: &[u8] = b"downloaded payload 12345";
    let (port, srv) = spawn_single_http_server(BODY);
    let url = format!("http://127.0.0.1:{port}/file.bin");

    let dst = std::env::temp_dir().join(format!("rszlm_download_{}.bin", std::process::id()));
    let dst_str = dst.to_str().unwrap().to_string();

    let downloader = HttpDownloader::new();
    let (tx, rx) = mpsc::channel();
    downloader.start(&url, &dst_str, move |code, err_msg, file_path| {
        let _ = tx.send((code, err_msg, file_path));
    });

    let (code, err_msg, saved_path) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for HttpDownloader");
    assert_eq!(code, 0, "HttpDownloader error: {err_msg}");
    assert_eq!(saved_path, dst_str);
    assert_eq!(std::fs::read(&dst).unwrap(), BODY);

    let _ = std::fs::remove_file(&dst);
    let _ = srv.join();
}
