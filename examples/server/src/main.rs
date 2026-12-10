use std::str::FromStr;
use std::sync::{Arc, LazyLock};

use axum::response::IntoResponse;
use axum::{body::Body, routing::get, Router};
use futures_util::StreamExt;
use hyper_util::{client::legacy::connect::HttpConnector, rt::TokioExecutor};
use rszlm_tokio_async::action::{
    EnvInitConfig, HookSubscriptions, ProxyConfig, RuntimeConfig, ServerConfig, StreamKey,
    ZlmEvent, ZlmHandle, ZlmRuntime,
};
use tokio_util::sync::CancellationToken;

const AXUM_PORT: u16 = 8552;

type Client = hyper_util::client::legacy::Client<HttpConnector, Body>;

static CLIENT: LazyLock<Client> = LazyLock::new(|| {
    hyper_util::client::legacy::Client::<(), ()>::builder(TokioExecutor::new())
        .build(HttpConnector::new())
});

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cancel = CancellationToken::new();

    let axum_cancel = cancel.clone();
    let axum_task = tokio::spawn(axum_start(AXUM_PORT, axum_cancel));

    let mut runtime = ZlmRuntime::start(RuntimeConfig {
        env_init: Some(EnvInitConfig {
            thread_num: Some(20),
            log_level: Some(0),
            log_mask: Some(0),
            ..Default::default()
        }),
        ini_options: vec![
            ("protocol.hls_demand".into(), "1".into()),
            ("protocol.rtsp_demand".into(), "1".into()),
            ("protocol.rtmp_demand".into(), "1".into()),
            ("protocol.ts_demand".into(), "1".into()),
            ("protocol.fmp4_demand".into(), "1".into()),
        ],
        servers: ServerConfig {
            http: Some((8553, false)),
            rtsp: Some((8554, false)),
            rtmp: Some((8555, false)),
            ..Default::default()
        },
        hooks: HookSubscriptions {
            http_request: true,
            ..Default::default()
        },
        http_matcher: Some(Arc::new(|parser| {
            let url = parser.url();
            url.starts_with("/test") || url.starts_with("/proxy")
        })),
        ..Default::default()
    })?;

    let handle = runtime.handle();
    let mut event_rx = runtime
        .take_events()
        .expect("event receiver must be available once");

    let event_cancel = cancel.clone();
    let event_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = event_cancel.cancelled() => break,
                maybe_event = event_rx.recv() => {
                    let Some(event) = maybe_event else { break };
                    handle_event(event, &handle);
                }
            }
        }
    });

    tokio::signal::ctrl_c().await?;
    cancel.cancel();
    let _ = event_task.await;
    let _ = axum_task.await;
    runtime.shutdown().await?;
    println!("zlm server stopped");
    Ok(())
}

fn handle_event(event: ZlmEvent, handle: &ZlmHandle) {
    match event {
        ZlmEvent::MediaNotFound { info, .. } => {
            let handle = handle.clone();
            let source = if info.app == "live" && info.stream == "test" {
                "mp4".to_string()
            } else {
                "rtsp://192.168.0.14:554/t01/1".to_string()
            };
            let key = StreamKey::new(info.vhost, info.app, info.stream);
            tokio::spawn(async move {
                let config = ProxyConfig {
                    options: vec![("rtp_type".into(), "0".into())],
                    ..Default::default()
                };
                if let Err(err) = handle.start_proxy(key.clone(), source, config).await {
                    eprintln!("start_proxy({key}) skipped/failed: {err}");
                }
            });
        }
        ZlmEvent::MediaNoReader(src) => {
            println!("MediaNoReader: app: {}, stream: {}", src.app, src.stream);
            let handle = handle.clone();
            let key = StreamKey::new(src.vhost, src.app, src.stream);
            tokio::spawn(async move {
                let _ = handle.stop_proxy(key).await;
            });
        }
        ZlmEvent::HttpRequest {
            request, responder, ..
        } => {
            if request.url.starts_with("/test") {
                responder.respond_string(200, &[("Content-Type", "text/plain")], "hello world");
                return;
            }
            if request.url.starts_with("/proxy") {
                tokio::spawn(async move {
                    let path = &request.url["/proxy".len()..];
                    let path_query = if request.query_str.is_empty() {
                        path.to_owned()
                    } else {
                        format!("{path}?{}", request.query_str)
                    };
                    let uri = format!("http://127.0.0.1:{AXUM_PORT}{path_query}");
                    let Ok(mut req) = hyper::Request::builder()
                        .method(request.method.as_str())
                        .uri(uri)
                        .body(Body::from(request.body))
                    else {
                        responder.respond_string(
                            400,
                            &[("Content-Type", "text/plain")],
                            "bad request",
                        );
                        return;
                    };
                    for (k, v) in request.headers {
                        if let (Ok(name), Ok(val)) = (
                            hyper::http::HeaderName::from_str(&k),
                            hyper::http::HeaderValue::from_str(&v),
                        ) {
                            req.headers_mut().insert(name, val);
                        }
                    }

                    let resp = CLIENT
                        .request(req)
                        .await
                        .map_err(|_| hyper::StatusCode::BAD_REQUEST)
                        .into_response();
                    let status = resp.status().as_u16() as i32;
                    let headers: Vec<(String, String)> = resp
                        .headers()
                        .iter()
                        .filter_map(|(k, v)| {
                            v.to_str().ok().map(|val| (k.to_string(), val.to_string()))
                        })
                        .collect();
                    let header_refs: Vec<(&str, &str)> = headers
                        .iter()
                        .map(|(k, v)| (k.as_str(), v.as_str()))
                        .collect();

                    let mut body_stream = resp.into_body().into_data_stream();
                    let mut body_bytes = Vec::new();
                    while let Some(Ok(chunk)) = body_stream.next().await {
                        body_bytes.extend_from_slice(&chunk);
                    }
                    responder.respond_bytes(status, &header_refs, &body_bytes);
                });
            }
        }
        _ => {}
    }
}

async fn axum_start(port: u16, cancel: CancellationToken) -> anyhow::Result<()> {
    let app = Router::new()
        .route("/", get(|| async { "Hello, axum world!" }))
        .route("/test", get(|| async { "Hello, axum test!" }));

    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{}", port)).await?;
    println!("listening on {}", listener.local_addr()?);
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            cancel.cancelled().await;
            println!("cancel");
        })
        .await
        .map_err(|e| e.into())
}
