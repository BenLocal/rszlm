use std::time::Duration;

use rszlm::{
    event::EVENTS,
    init::EnvInitBuilder,
    media::RtpSendConType,
    server::{rtp_get_info, RtpServerBuilder, RtpServerTcpMode},
};

/// GB28181 RTP ingest + optional cascade forwarding example.
///
/// Usage: rtp [port] [stream_id] [tcp_mode] [multiplex] [forward_ip:forward_port]
///   port       Listening port (0 or omitted for random)
///   stream_id  Bound stream ID (default "rtp_test")
///   tcp_mode   0 UDP only / 1 TCP passive (default) / 2 TCP active
///   multiplex  1 enable single-port multiplexing by SSRC (default 0)
///   forward    Optional; forward registered stream via PS-RTP to this address (UDP active)
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().map(|s| s.parse()).transpose()?.unwrap_or(0);
    let stream_id = args.next().unwrap_or_else(|| "rtp_test".to_string());
    let tcp_mode = match args.next().as_deref() {
        None | Some("1") => RtpServerTcpMode::Passive,
        Some("0") => RtpServerTcpMode::Disabled,
        Some("2") => RtpServerTcpMode::Active,
        Some(other) => anyhow::bail!("tcp_mode 应为 0/1/2，收到 {other}"),
    };
    let multiplex = args.next().as_deref() == Some("1");
    let forward = args
        .next()
        .map(|s| -> anyhow::Result<(String, u16)> {
            let (ip, port) = s
                .split_once(':')
                .ok_or_else(|| anyhow::anyhow!("forward 格式应为 ip:port"))?;
            Ok((ip.to_string(), port.parse()?))
        })
        .transpose()?;

    EnvInitBuilder::new()
        .log_level(0)
        .log_mask(2)
        .thread_num(4)
        .build();

    let server = RtpServerBuilder::new(&stream_id)
        .port(port)
        .tcp_mode(tcp_mode)
        .multiplex(multiplex)
        .build();
    {
        let stream_id = stream_id.clone();
        server.on_detach(move || println!("[{stream_id}] rtp 收流超时 detach"));
    }
    println!("rtp server 监听 udp/tcp 端口 {}", server.bind_port());

    if let Some((fwd_ip, fwd_port)) = forward {
        let want_stream = stream_id.clone();
        EVENTS.write().unwrap().on_media_changed(move |msg| {
            if let rszlm::event::MediaChangedMessage::Regist(source) = msg {
                // Each stream registers under multiple schemas (rtsp/rtmp/...); forward once on rtsp.
                if source.schema() == "rtsp" && source.stream() == want_stream {
                    println!(
                        "[{}] 已注册，开始转发到 {}:{}",
                        want_stream, fwd_ip, fwd_port
                    );
                    source.start_send_rtp(
                        &fwd_ip,
                        fwd_port,
                        "12345678",
                        RtpSendConType::UdpActive,
                        None,
                        |local_port, err, msg| {
                            println!(
                                "startSendRtp 结果: local_port={local_port} err={err} msg={msg}"
                            );
                        },
                    );
                }
            }
        });
    }

    loop {
        std::thread::sleep(Duration::from_secs(5));
        match rtp_get_info("rtp", &stream_id) {
            Some(info) if info.exist => println!(
                "[{}] 收流中: peer {}:{} -> local {}:{} ({})",
                stream_id,
                info.peer_ip,
                info.peer_port,
                info.local_ip,
                info.local_port,
                info.identifier
            ),
            _ => println!("[{stream_id}] 暂无 rtp 推流"),
        }
    }
}
