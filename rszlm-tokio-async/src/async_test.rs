use std::{
    future::Future,
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::Arc,
    thread,
    time::Duration,
};

use tokio::sync::oneshot;

use rszlm::{
    frame::Frame,
    httpclient::{HttpDownloader, HttpRequester},
    media::Media,
    obj::{AudioCodecArgs, CodecArgs, CodecId, Track},
    thread::EventThread,
    util::log_printf,
    DEFAULT_VHOST,
};

use crate::{
    action::{
        ActionError, HookSubscriptions, ProxyConfig, RtpServerConfig, RuntimeConfig, ServerConfig,
        SourceFilter, StreamKey, ZlmEvent, ZlmRuntime,
    },
    async_api::{self, FrameStream},
    test_helpers::{init_zlm, EVENT_LOCK, H264_IDR, H264_PPS, H264_SPS},
};

fn block_on<F: Future>(fut: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("build tokio current-thread runtime")
        .block_on(fut)
}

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
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-Async: rszlm\r\nConnection: close\r\n\r\n",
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

async fn send_raw_http_get(port: u16, path: &str) -> String {
    let path = path.to_string();
    let (tx, rx) = oneshot::channel();
    thread::spawn(move || {
        let mut stream =
            TcpStream::connect(("127.0.0.1", port)).expect("connect to ZLM HTTP server");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let req =
            format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        let _ = stream.read_to_string(&mut resp);
        let _ = tx.send(resp);
    });
    rx.await.expect("HTTP client thread panicked")
}

#[test]
fn async_api_statistic_thread_and_http() {
    init_zlm();

    block_on(async {
        let stat = async_api::get_statistic()
            .await
            .expect("get_statistic should succeed");
        assert!(!stat.is_empty());

        let t = EventThread::from_pool();
        let v1 = async_api::spawn_on_thread(&t, || 40 + 2)
            .await
            .expect("spawn_on_thread");
        assert_eq!(v1, 42);

        let v2 = async_api::spawn_on_thread_delay(&t, 10, || "delayed")
            .await
            .expect("spawn_on_thread_delay");
        assert_eq!(v2, "delayed");

        const BODY: &[u8] = b"async http body";
        let (port, srv) = spawn_single_http_server(BODY);
        let mut requester = HttpRequester::new();
        requester.set_method("GET");
        let resp =
            async_api::http_request(&mut requester, &format!("http://127.0.0.1:{port}/a"), 5.0)
                .await
                .expect("async http_request");
        assert!(resp.status.contains("200"));
        assert_eq!(resp.body, BODY);
        assert_eq!(
            resp.headers.get("X-Async").map(String::as_str),
            Some("rszlm")
        );
        let _ = srv.join();

        const DL_BODY: &[u8] = b"async download bytes";
        let (dl_port, dl_srv) = spawn_single_http_server(DL_BODY);
        let dst = std::env::temp_dir().join(format!("rszlm_async_dl_{}.bin", std::process::id()));
        let dst_str = dst.to_str().unwrap().to_string();
        let downloader = HttpDownloader::new();
        let saved = async_api::http_download(
            &downloader,
            &format!("http://127.0.0.1:{dl_port}/dl.bin"),
            &dst_str,
        )
        .await
        .expect("async http_download");
        assert_eq!(saved, dst_str);
        assert_eq!(std::fs::read(&dst).unwrap(), DL_BODY);
        let _ = std::fs::remove_file(&dst);
        let _ = dl_srv.join();
    });
}

#[test]
fn async_api_frame_stream_receives_and_drops_backpressure() {
    init_zlm();

    block_on(async {
        let track = Track::new(
            CodecId::AAC,
            Some(CodecArgs::Audio(AudioCodecArgs {
                channels: 2,
                sample_rate: 44100,
            })),
        );
        let mut stream = FrameStream::subscribe(&track, 1);

        let payload = [0x11u8, 0x22, 0x33, 0x44];
        track.input_frame(&Frame::new(CodecId::AAC, 10, 10, payload));
        track.input_frame(&Frame::new(CodecId::AAC, 20, 20, payload));
        track.input_frame(&Frame::new(CodecId::AAC, 30, 30, payload));

        let first = stream.recv().await.expect("expected first queued frame");
        assert_eq!(first.dts(), 10);
        assert_eq!(stream.dropped_count(), 2);

        drop(stream);
        // Subsequent frames must not panic after FrameStream unregisters its delegate.
        track.input_frame(&Frame::new(CodecId::AAC, 40, 40, payload));
    });
}

#[cfg(feature = "webrtc")]
#[test]
fn async_api_webrtc_answer_sdp() {
    init_zlm();

    block_on(async {
        let err = async_api::get_answer_sdp("play", "invalid-sdp", "rtc://127.0.0.1/live/test")
            .await
            .expect_err("invalid SDP should return AsyncError");
        assert!(!err.to_string().is_empty());
    });
}

#[test]
fn action_runtime_lifecycle_resources_and_logs() {
    init_zlm();
    let _guard = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    block_on(async {
        let mut rt = ZlmRuntime::start(RuntimeConfig {
            hooks: HookSubscriptions {
                log: true,
                ..Default::default()
            },
            stop_servers_on_shutdown: false,
            ..Default::default()
        })
        .expect("start ZlmRuntime");

        // Singleton guard rejects a second concurrent runtime.
        assert_eq!(
            ZlmRuntime::start(RuntimeConfig {
                stop_servers_on_shutdown: false,
                ..Default::default()
            })
            .err(),
            Some(ActionError::AlreadyRunning)
        );

        let handle = rt.handle();
        let mut events = rt.take_events().expect("take_events");
        let mut logs = rt.take_logs().expect("take_logs");

        // Isolated log channel receives log_printf without polluting event_rx.
        log_printf(
            2,
            file!(),
            "async_test",
            line!() as i32,
            "rszlm_action_log_probe",
        );
        let log_msg = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let msg = logs.recv().await.expect("log channel open");
                if msg.message.contains("rszlm_action_log_probe") {
                    break msg;
                }
            }
        })
        .await
        .expect("timed out waiting for log_rx");
        assert!(log_msg.message.contains("rszlm_action_log_probe"));

        // Managed proxy player CRUD.
        let proxy_key = StreamKey::with_default_vhost("action_proxy_app", "action_proxy_s1");
        handle
            .start_proxy(
                proxy_key.clone(),
                "rtsp://127.0.0.1:1/nonexistent",
                ProxyConfig {
                    retry_count: Some(0),
                    ..Default::default()
                },
            )
            .await
            .expect("start_proxy");
        assert!(matches!(
            handle
                .start_proxy(
                    proxy_key.clone(),
                    "rtsp://127.0.0.1:1/nonexistent",
                    ProxyConfig::default(),
                )
                .await,
            Err(ActionError::AlreadyExists(_))
        ));
        assert_eq!(
            handle.list_proxies().await.unwrap(),
            vec![proxy_key.clone()]
        );
        assert!(handle.stop_proxy(proxy_key.clone()).await.unwrap());
        assert!(handle.list_proxies().await.unwrap().is_empty());

        // Managed RTP server CRUD.
        let rtp_port = handle
            .open_rtp_server("action_rtp_s1", RtpServerConfig::default())
            .await
            .expect("open_rtp_server");
        assert!(rtp_port > 0);
        assert_eq!(
            handle.list_rtp_servers().await.unwrap(),
            vec![("action_rtp_s1".to_string(), rtp_port)]
        );
        assert!(handle.close_rtp_server("action_rtp_s1").await.unwrap());
        assert!(handle.list_rtp_servers().await.unwrap().is_empty());

        // Registered Media -> MediaRegist event -> list_sources -> close_source -> MediaUnregist.
        let media =
            Media::new_with_default_vhost("action_src_app", "action_src_stream", 0.0, false, false);
        assert!(media.init_video(CodecId::H264, 16, 16, 25.0, 0));
        media.init_complete();
        assert!(media.input_h264(H264_SPS, 0, 0));
        assert!(media.input_h264(H264_PPS, 0, 0));
        assert!(media.input_h264(H264_IDR, 0, 0));
        assert!(media.input_h264(H264_IDR, 40, 40));

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match events.recv().await.expect("events open") {
                    ZlmEvent::MediaRegist(src)
                        if src.app == "action_src_app"
                            && src.stream == "action_src_stream"
                            && src.schema == "rtsp" =>
                    {
                        break;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("timed out waiting for MediaRegist");

        let found = handle
            .list_sources(SourceFilter {
                app: Some("action_src_app".into()),
                stream: Some("action_src_stream".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(!found.is_empty());
        assert_eq!(found[0].vhost, DEFAULT_VHOST);

        let stat = handle.get_statistic().await.expect("handle.get_statistic");
        assert!(!stat.is_empty());

        drop(media);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match events.recv().await.expect("events open") {
                    ZlmEvent::MediaUnregist(src)
                        if src.app == "action_src_app"
                            && src.stream == "action_src_stream"
                            && src.schema == "rtsp" =>
                    {
                        break;
                    }
                    _ => {}
                }
            }
        })
        .await
        .expect("timed out waiting for MediaUnregist");

        rt.shutdown().await.expect("shutdown runtime");
    });

    // After shutdown, another ZlmRuntime can start cleanly.
    block_on(async {
        let rt = ZlmRuntime::start(RuntimeConfig {
            stop_servers_on_shutdown: false,
            ..Default::default()
        })
        .expect("restart ZlmRuntime after shutdown");
        rt.handle().shutdown().await.expect("shutdown via handle");
        rt.shutdown().await.expect("join already stopped runtime");
    });
}

#[test]
fn action_runtime_async_http_hook_and_drop_fallback() {
    init_zlm();
    let _guard = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    block_on(async {
        let mut rt = ZlmRuntime::start(RuntimeConfig {
            servers: ServerConfig {
                http: Some((0, false)),
                ..Default::default()
            },
            hooks: HookSubscriptions {
                http_request: true,
                ..Default::default()
            },
            http_matcher: Some(Arc::new(|parser| {
                let url = parser.url();
                url == "/async-ping" || url == "/async-drop"
            })),
            stop_servers_on_shutdown: false,
            ..Default::default()
        })
        .expect("start ZlmRuntime with HTTP server");

        let http_port = rt.bound_ports().http.expect("ephemeral http port");
        assert!(http_port > 0);
        let mut events = rt.take_events().expect("take_events");

        let responder_task = tokio::spawn(async move {
            let mut handled = 0;
            while handled < 2 {
                let Some(ev) = events.recv().await else {
                    break;
                };
                if let ZlmEvent::HttpRequest {
                    request, responder, ..
                } = ev
                {
                    handled += 1;
                    if request.url == "/async-ping" {
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(20)).await;
                            responder.respond_string(
                                200,
                                &[("Content-Type", "text/plain")],
                                "pong-async",
                            );
                        });
                    } else if request.url == "/async-drop" {
                        // Dropping responder without calling respond_* must send a 500 fallback.
                        drop(responder);
                    }
                }
            }
        });

        let ping_resp = send_raw_http_get(http_port, "/async-ping").await;
        assert!(
            ping_resp.contains("200") && ping_resp.contains("pong-async"),
            "unexpected /async-ping response: {ping_resp}"
        );

        let drop_resp = send_raw_http_get(http_port, "/async-drop").await;
        assert!(
            drop_resp.contains("500") && drop_resp.contains("internal handler dropped"),
            "unexpected /async-drop response: {drop_resp}"
        );

        let _ = responder_task.await;
        rt.shutdown().await.expect("shutdown HTTP runtime");
    });
}

#[test]
fn canceled_actor_clears_hooks_and_reports_failure() {
    init_zlm();
    let _lock = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for poll_actor in [false, true] {
        let (rt, events) = block_on(async {
            let mut rt = ZlmRuntime::start(RuntimeConfig {
                stop_servers_on_shutdown: false,
                ..Default::default()
            })
            .unwrap();
            if poll_actor {
                rt.handle().list_proxies().await.unwrap();
            }
            let events = rt.take_events().unwrap();
            (rt, events)
        });
        // block_on drops its current-thread Tokio runtime, canceling the actor.
        assert!(events.is_closed());
        assert!(matches!(
            block_on(rt.shutdown()),
            Err(ActionError::ActorFailed(_))
        ));
    }
}

fn occupy_tcp_port(addr: std::net::SocketAddr) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Socket, Type};

    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, None)?;
    if addr.is_ipv6() {
        // Match ZLM's dual-stack listener so IPv4 conflicts are detected too.
        socket.set_only_v6(false)?;
    }
    // ZLM's SO_REUSEADDR can share an ordinary Windows listener's port.
    #[cfg(windows)]
    socket.set_exclusive_address(true)?;
    socket.bind(&addr.into())?;
    socket.listen(1)?;
    Ok(socket.into())
}

#[test]
fn failed_start_rolls_back_listeners_even_when_normal_shutdown_preserves_them() {
    init_zlm();
    let _lock = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    block_on(async {
        // ZLM binds IPv6 wildcard sockets when IPv6 is available.
        let occupied = occupy_tcp_port(([0; 8], 0).into())
            .or_else(|_| occupy_tcp_port(([0; 4], 0).into()))
            .unwrap();
        let addr = occupied.local_addr().unwrap();
        let free = occupy_tcp_port((addr.ip(), 0).into()).unwrap();
        let http = free.local_addr().unwrap().port();
        drop(free);
        let (tx, mut logs) = tokio::sync::mpsc::unbounded_channel();
        rszlm::event::EVENTS
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .on_log(move |msg| {
                if msg.message.contains("rollback_hook_probe") {
                    let _ = tx.send(());
                }
            });
        let result = ZlmRuntime::start(RuntimeConfig {
            servers: ServerConfig {
                http: Some((http, false)),
                rtsp: Some((addr.port(), false)),
                ..Default::default()
            },
            hooks: HookSubscriptions {
                http_request: true,
                ..Default::default()
            },
            stop_servers_on_shutdown: false,
            ..Default::default()
        });
        assert!(matches!(
            result,
            Err(ActionError::ServerBindFailed { name: "rtsp", .. })
        ));
        log_printf(
            2,
            file!(),
            "async_test",
            line!() as i32,
            "rollback_hook_probe",
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), logs.recv())
                .await
                .unwrap(),
            Some(())
        );
        // Socket closure may finish on a native poller.
        tokio::time::timeout(Duration::from_secs(3), async {
            while occupy_tcp_port((addr.ip(), http).into()).is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("HTTP listener leaked after RTSP failed");
        let rt = ZlmRuntime::start(RuntimeConfig {
            stop_servers_on_shutdown: false,
            ..Default::default()
        })
        .unwrap();
        rt.shutdown().await.unwrap();
    });
}

#[test]
fn canceled_creation_requests_leave_no_managed_resources() {
    use crate::action::{PusherKey, ZlmAction};
    init_zlm();
    let _lock = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    block_on(async {
        let rt = ZlmRuntime::start(RuntimeConfig {
            stop_servers_on_shutdown: false,
            ..Default::default()
        })
        .unwrap();
        let h = rt.handle();
        // On this single-thread runtime all reply receivers disappear before
        // the actor can process the commands.
        h.try_dispatch(ZlmAction::StartProxy {
            key: StreamKey::with_default_vhost("live", "canceled"),
            url: "rtsp://127.0.0.1:1/test".into(),
            config: Default::default(),
            reply: oneshot::channel().0,
        })
        .unwrap();
        h.try_dispatch(ZlmAction::StartPusher {
            key: PusherKey::with_default_vhost("rtsp", "live", "canceled"),
            url: "rtsp://127.0.0.1:1/test".into(),
            config: Default::default(),
            reply: oneshot::channel().0,
        })
        .unwrap();
        let mut open = Box::pin(h.open_rtp_server("canceled", Default::default()));
        std::future::poll_fn(|cx| {
            assert!(open.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(open);
        assert!(h.list_proxies().await.unwrap().is_empty());
        assert!(h.list_pushers().await.unwrap().is_empty());
        assert!(h.list_rtp_servers().await.unwrap().is_empty());
        rt.shutdown().await.unwrap();
    });
}

#[test]
fn shutdown_survives_a_full_queue_and_a_dropped_waiter() {
    use crate::action::ZlmAction;
    init_zlm();
    let _lock = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    block_on(async {
        let rt = ZlmRuntime::start(RuntimeConfig {
            action_buffer: 1,
            stop_servers_on_shutdown: false,
            ..Default::default()
        })
        .unwrap();
        let h = rt.handle();
        let (reply, rx) = oneshot::channel();
        h.try_dispatch(ZlmAction::ListProxies { reply }).unwrap();
        drop(rt.shutdown());
        tokio::time::timeout(Duration::from_secs(2), async {
            assert!(rx.await.is_err());
            assert_eq!(h.list_proxies().await, Err(ActionError::RuntimeClosed));
        })
        .await
        .unwrap();
        let next = ZlmRuntime::start(RuntimeConfig {
            stop_servers_on_shutdown: false,
            ..Default::default()
        })
        .unwrap();
        next.shutdown().await.unwrap();
    });
}

#[test]
fn direct_async_http_matches_limits_and_cancels() {
    use crate::{AsyncEventOptions, EventAsyncExt};
    use rszlm::event::EVENTS;

    init_zlm();
    let _guard = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    block_on(async {
        let (started, mut rx) = tokio::sync::mpsc::unbounded_channel();
        EVENTS
            .write()
            .unwrap()
            .with_async_options(AsyncEventOptions {
                max_concurrency: 1,
                timeout: None,
            })
            .on_http_request_async(
                |req| req.url().starts_with("/direct/"),
                move |msg| {
                    let started = started.clone();
                    async move {
                        tokio::task::yield_now().await;
                        if msg.request.url == "/direct/wait" {
                            started.send(()).unwrap();
                            std::future::pending::<()>().await;
                        }
                        msg.responder.respond_string(200, &[], "direct-response");
                    }
                },
            )
            .unwrap();
        let port = rszlm::server::http_server_start(0, false);
        assert_ne!(port, 0);
        let ping = send_raw_http_get(port, "/direct/ping").await;
        assert!(
            ping.contains("200") && ping.contains("direct-response"),
            "{ping}"
        );
        let unmatched = send_raw_http_get(port, "/unmatched").await;
        assert!(
            !unmatched.contains("direct-response") && !unmatched.is_empty(),
            "{unmatched}"
        );

        let pending = tokio::spawn(send_raw_http_get(port, "/direct/wait"));
        tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let overloaded = send_raw_http_get(port, "/direct/busy").await;
        assert!(
            overloaded.contains("internal handler dropped"),
            "{overloaded}"
        );
        EVENTS.write().unwrap().clear_http_request();
        let cancelled = pending.await.unwrap();
        assert!(
            cancelled.contains("internal handler dropped"),
            "{cancelled}"
        );

        EVENTS
            .write()
            .unwrap()
            .with_async_options(AsyncEventOptions {
                timeout: Some(Duration::from_millis(20)),
                ..Default::default()
            })
            .on_http_request_async(
                |_| true,
                |msg| async move {
                    std::future::pending::<()>().await;
                    msg.responder.respond_string(200, &[], "unreachable");
                },
            )
            .unwrap();
        let expired = send_raw_http_get(port, "/direct/timeout").await;
        EVENTS.write().unwrap().clear_http_request();
        assert!(expired.contains("internal handler dropped"), "{expired}");
    });
}

#[test]
fn direct_async_log_uses_registration_runtime_and_excludes_actor() {
    use crate::{AsyncEventOptions, EventAsyncExt, EventRegistrationError};
    use rszlm::event::EVENTS;

    init_zlm();
    let _guard = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(
        EVENTS.write().unwrap().on_log_async(|_| async {}),
        Err(EventRegistrationError::NoRuntime)
    );
    block_on(async {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        EVENTS
            .write()
            .unwrap()
            .on_log_async(move |msg| {
                let tx = tx.clone();
                async move {
                    if msg.message.contains("direct_async_probe") {
                        tokio::task::yield_now().await;
                        let _ = tx.send(thread::current().id());
                    }
                }
            })
            .unwrap();
        assert_eq!(
            EVENTS
                .write()
                .unwrap()
                .with_async_options(AsyncEventOptions {
                    max_concurrency: 0,
                    ..Default::default()
                })
                .on_log_async(|_| async {}),
            Err(EventRegistrationError::InvalidConcurrency)
        );
        assert!(matches!(
            ZlmRuntime::start(RuntimeConfig::default()),
            Err(ActionError::AlreadyRunning)
        ));
        log_printf(
            2,
            file!(),
            "async_test",
            line!() as i32,
            "direct_async_probe",
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap(),
            Some(thread::current().id())
        );
        EVENTS.write().unwrap().clear_log();
        let rt = ZlmRuntime::start(RuntimeConfig {
            stop_servers_on_shutdown: false,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            EVENTS.write().unwrap().on_log_async(|_| async {}),
            Err(EventRegistrationError::ActorActive)
        );
        rt.shutdown().await.unwrap();
    });
}

#[test]
fn direct_media_snapshots_survive_callback_and_source_drop() {
    use crate::{event::MediaChangedEvent, EventAsyncExt};
    use rszlm::event::EVENTS;
    init_zlm();
    let _guard = EVENT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    block_on(async {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        EVENTS
            .write()
            .unwrap()
            .on_media_changed_async(move |event| {
                let tx = tx.clone();
                async move {
                    tokio::task::yield_now().await;
                    let src = match &event {
                        MediaChangedEvent::Regist(s) | MediaChangedEvent::UnRegist(s) => s,
                    };
                    if src.stream == "direct_snap" && src.schema == "rtsp" {
                        let _ = tx.send(event);
                    }
                }
            })
            .unwrap();

        let media = Media::new_with_default_vhost("direct", "direct_snap", 0.0, false, false);
        assert!(media.init_video(CodecId::H264, 16, 16, 25.0, 0));
        media.init_complete();
        assert!(media.input_h264(H264_SPS, 0, 0));
        assert!(media.input_h264(H264_PPS, 0, 0));
        assert!(media.input_h264(H264_IDR, 0, 0));
        assert!(media.input_h264(H264_IDR, 40, 40));
        let registered = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap();
        drop(media);
        let removed = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap();
        EVENTS.write().unwrap().clear_media_changed();
        assert!(
            matches!(registered, Some(MediaChangedEvent::Regist(s)) if !s.origin_type_str.is_empty())
        );
        assert!(
            matches!(removed, Some(MediaChangedEvent::UnRegist(s)) if s.app == "direct" && s.origin_type_str.is_empty())
        );
    });
}
