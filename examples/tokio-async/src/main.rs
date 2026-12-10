use std::sync::Arc;

use rszlm_tokio_async::{
    action::{
        EnvInitConfig, HookSubscriptions, RtpServerConfig, RuntimeConfig, ServerConfig,
        SourceFilter, ZlmEvent, ZlmHandle, ZlmRuntime,
    },
    async_api::{self, FrameStream},
    rszlm::{
        frame::Frame,
        httpclient::HttpRequester,
        obj::{AudioCodecArgs, CodecArgs, CodecId, Track},
        thread::EventThread,
    },
};

const LOG_CONSOLE: i32 = 1;
const LOG_CALLBACK: i32 = 4;

struct CliArgs {
    once: bool,
    http_port: u16,
}

fn parse_args() -> anyhow::Result<CliArgs> {
    let mut once = false;
    let mut custom_port: Option<u16> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--once" => once = true,
            "--port" => {
                let raw = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--port requires a u16 argument"))?;
                custom_port = Some(raw.parse()?);
            }
            "--help" | "-h" => {
                println!(
                    "Usage: cargo run -p tokio-async [-- [--once] [--port <http_port>]]\n  --once          Bind ephemeral ports, run the self-test walkthrough, and exit\n  --port <u16>    Override HTTP listen port (default: 8080, or 0 with --once)"
                );
                std::process::exit(0);
            }
            other => anyhow::bail!("unknown argument: {other}"),
        }
    }

    let http_port = custom_port.unwrap_or(if once { 0 } else { 8080 });
    Ok(CliArgs { once, http_port })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = parse_args()?;
    let (rtsp_port, rtmp_port) = if cli.once { (0, 0) } else { (8554, 19350) };

    let mut runtime = ZlmRuntime::start(RuntimeConfig {
        env_init: Some(EnvInitConfig {
            thread_num: Some(2),
            log_level: Some(2),
            log_mask: Some(LOG_CONSOLE | LOG_CALLBACK),
            ..Default::default()
        }),
        servers: ServerConfig {
            http: Some((cli.http_port, false)),
            rtsp: Some((rtsp_port, false)),
            rtmp: Some((rtmp_port, false)),
            ..Default::default()
        },
        hooks: HookSubscriptions {
            http_request: true,
            media_play: true,
            media_publish: true,
            log: true,
            ..Default::default()
        },
        http_matcher: Some(Arc::new(|parser| parser.url().starts_with("/api/"))),
        ..Default::default()
    })?;

    let handle = runtime.handle();
    let bound = handle.bound_ports().clone();
    let http_port = bound
        .http
        .ok_or_else(|| anyhow::anyhow!("HTTP server port missing"))?;
    println!(
        "ZlmRuntime started: http=:{}, rtsp=:{:?}, rtmp=:{:?}",
        http_port, bound.rtsp, bound.rtmp
    );

    let mut log_rx = runtime.take_logs().expect("log receiver");
    let log_task = tokio::spawn(async move {
        let mut seen = 0u64;
        while let Some(log) = log_rx.recv().await {
            seen += 1;
            if seen <= 5 {
                println!(
                    "[zlm-log #{seen}] lvl={} {}:{} | {}",
                    log.level, log.file, log.line, log.message
                );
            }
        }
        println!("[zlm-log] channel closed after {seen} messages");
    });

    let mut event_rx = runtime.take_events().expect("event receiver");
    let event_handle = handle.clone();
    let event_task = tokio::spawn(async move {
        while let Some(event) = event_rx.recv().await {
            handle_event(event, &event_handle);
        }
    });

    run_walkthrough(&handle, http_port).await?;

    if !cli.once {
        println!(
            "Endpoints ready (Ctrl-C to stop): http://127.0.0.1:{http_port}/api/{{stats,sources,rtp}}"
        );
        tokio::signal::ctrl_c().await?;
    }

    println!(
        "Shutting down (dropped_events={}, dropped_logs={})",
        handle.dropped_events(),
        handle.dropped_logs()
    );
    runtime.shutdown().await?;
    let _ = event_task.await;
    let _ = log_task.await;
    println!("ZlmRuntime stopped cleanly.");
    Ok(())
}

fn handle_event(event: ZlmEvent, handle: &ZlmHandle) {
    match event {
        ZlmEvent::HttpRequest {
            request, responder, ..
        } => {
            let handle = handle.clone();
            tokio::spawn(async move {
                match request.url.as_str() {
                    "/api/stats" => match handle.get_statistic().await {
                        Ok(stats) => {
                            responder.respond_string(
                                200,
                                &[("Content-Type", "text/plain; charset=utf-8")],
                                &stats,
                            );
                        }
                        Err(err) => {
                            responder.respond_string(
                                500,
                                &[("Content-Type", "text/plain")],
                                &err.to_string(),
                            );
                        }
                    },
                    "/api/sources" => match handle.list_sources(SourceFilter::default()).await {
                        Ok(sources) => {
                            let body = if sources.is_empty() {
                                "[]\n".to_string()
                            } else {
                                sources
                                    .into_iter()
                                    .map(|s| {
                                        format!(
                                            "{}://{}/{}/{} (readers={})",
                                            s.schema, s.vhost, s.app, s.stream, s.reader_count
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            };
                            responder.respond_string(200, &[("Content-Type", "text/plain")], &body);
                        }
                        Err(err) => {
                            responder.respond_string(
                                500,
                                &[("Content-Type", "text/plain")],
                                &err.to_string(),
                            );
                        }
                    },
                    "/api/rtp" => match handle.list_rtp_servers().await {
                        Ok(servers) => {
                            let body = format!("{servers:?}");
                            responder.respond_string(200, &[("Content-Type", "text/plain")], &body);
                        }
                        Err(err) => {
                            responder.respond_string(
                                500,
                                &[("Content-Type", "text/plain")],
                                &err.to_string(),
                            );
                        }
                    },
                    _ => {
                        responder.respond_string(
                            404,
                            &[("Content-Type", "text/plain")],
                            "not found",
                        );
                    }
                }
            });
        }
        ZlmEvent::MediaPlay {
            info,
            sender,
            responder,
        } => {
            if info.params.contains("deny=1") {
                println!(
                    "[auth] deny play {}/{}/{} from {}",
                    info.vhost, info.app, info.stream, sender.peer_ip
                );
                responder.deny("blocked by deny=1 query param");
            } else {
                responder.allow();
            }
        }
        ZlmEvent::MediaPublish {
            info, responder, ..
        } => {
            if info.params.contains("deny=1") {
                println!(
                    "[auth] deny publish {}/{}/{}",
                    info.vhost, info.app, info.stream
                );
                responder.deny("publish blocked by deny=1 query param");
            } else {
                responder.allow(false, false);
            }
        }
        ZlmEvent::MediaRegist(src) => {
            println!(
                "[event] MediaRegist {}://{}/{}/{}",
                src.schema, src.vhost, src.app, src.stream
            );
        }
        ZlmEvent::MediaUnregist(src) => {
            println!(
                "[event] MediaUnregist {}://{}/{}/{}",
                src.schema, src.vhost, src.app, src.stream
            );
        }
        ZlmEvent::MediaNoReader(src) => {
            println!(
                "[event] MediaNoReader {}://{}/{}/{}",
                src.schema, src.vhost, src.app, src.stream
            );
        }
        _ => {}
    }
}

async fn run_walkthrough(handle: &ZlmHandle, http_port: u16) -> anyhow::Result<()> {
    // 1) Run closure on a ZLMediaKit event poller thread without blocking Tokio.
    let poller_name = async_api::spawn_on_thread(&EventThread::from_pool(), || {
        "executed on ZLM EventPoller thread".to_string()
    })
    .await?;
    println!("[async_api] spawn_on_thread => {poller_name}");

    // 2) Manage an RTP server via ZlmHandle.
    let rtp_port = handle
        .open_rtp_server("demo_rtp", RtpServerConfig::default())
        .await?;
    let active_rtp = handle.list_rtp_servers().await?;
    println!("[action] open_rtp_server(demo_rtp) => port={rtp_port}, list={active_rtp:?}");
    let closed = handle.close_rtp_server("demo_rtp").await?;
    println!("[action] close_rtp_server(demo_rtp) => {closed}");

    // 3) Round-trip an async HTTP request against ZlmRuntime's own /api/stats hook.
    let mut requester = HttpRequester::new();
    requester.set_method("GET");
    let stats_url = format!("http://127.0.0.1:{http_port}/api/stats");
    let resp = async_api::http_request(&mut requester, &stats_url, 5.0).await?;
    println!(
        "[async_api] GET {stats_url} => status={}, body_bytes={}",
        resp.status.trim(),
        resp.body.len()
    );

    // 4) Subscribe to a Track with bounded FrameStream (capacity=1) to observe backpressure.
    let track = Track::new(
        CodecId::AAC,
        Some(CodecArgs::Audio(AudioCodecArgs {
            channels: 2,
            sample_rate: 44100,
        })),
    );
    let mut frames = FrameStream::subscribe(&track, 1);
    let payload = [0x11u8, 0x22, 0x33, 0x44];
    track.input_frame(&Frame::new(CodecId::AAC, 10, 10, payload));
    track.input_frame(&Frame::new(CodecId::AAC, 20, 20, payload));
    track.input_frame(&Frame::new(CodecId::AAC, 30, 30, payload));
    let first = frames
        .recv()
        .await
        .ok_or_else(|| anyhow::anyhow!("expected frame from FrameStream"))?;
    println!(
        "[async_api] FrameStream recv dts={}, dropped={}",
        first.dts(),
        frames.dropped_count()
    );

    Ok(())
}
