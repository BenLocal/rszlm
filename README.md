# rszlm

ZLMediaKit rust api

### Workspace 结构

- `rszlm-sys/`：ZLMediaKit C API 的底层 FFI 与 bindgen 封装
- `rszlm/`：核心同步与事件回调安全封装 crate
- `rszlm-tokio-async/`：基于 Tokio 的异步封装（`async_api`）、异步事件（`event`）与单 Actor 运行时（`action`）
- `examples/*`：`tokio-async`、`server`、`mp4`、`rtp`、`gst` 示例程序

## 构建说明

### 依赖

1. [rust-bindgen](https://github.com/rust-lang/rust-bindgen)  
   需要安装 `Clang` 环境。  
   参考：[bindgen requirements](https://rust-lang.github.io/rust-bindgen/requirements.html)

2. [ZLMediaKit](https://github.com/ZLMediaKit/ZLMediaKit)  
   参考：[快速开始](https://github.com/ZLMediaKit/ZLMediaKit/wiki/%E5%BF%AB%E9%80%9F%E5%BC%80%E5%A7%8B)

   `rszlm-sys` 在构建时按以下优先级获取 ZLMediaKit：

   1. 若设置了 `ZLM_DIR`，直接使用该目录下已编译好的库（该路径需包含 `include`、`lib`、`bin` 文件夹，并将 `bin` 加入 `PATH`）。优先级最高，跳过下载与源码编译。
   2. 否则，**动态库（默认）** 会自动从 [ZLMediaKit-Build releases](https://github.com/BenLocal/ZLMediaKit-Build/releases) 下载与目标平台对应的预编译产物，无需在本地安装 ZLMediaKit 或其编译工具链。下载地址由环境变量 `ZLM_RELEASE_URL` 控制。
   3. **静态库（`static` feature）**，或显式设置 `ZLM_BUILD_FROM_SOURCE=1` 时，会拉取 ZLMediaKit 源码在本地编译（预编译包的 C API 仅以动态库 `libmk_api.so` 提供，无法用于静态链接）。

### 环境变量

| 环境变量 | 说明 | 默认值 |
| --- | --- | --- |
| `ZLM_DIR` | 指向已编译安装好的 ZLMediaKit 目录（含 `include`/`lib`/`bin`）。设置后优先级最高，跳过下载与源码编译。支持 `${VAR}` 形式的变量展开。 | 未设置 |
| `ZLM_RELEASE_URL` | 预编译 release 的下载地址。可为基础 URL（自动追加对应平台的资源文件名），也可为以 `.tar.gz`/`.zip` 结尾的完整压缩包 URL。 | `https://github.com/BenLocal/ZLMediaKit-Build/releases/latest/download` |
| `ZLM_BRANCH` | 选择 release 中对应分支的产物（资源名形如 `zlmediakit_<branch>_<os>_<arch>_latest`）。 | `master` |
| `ZLM_BUILD_FROM_SOURCE` | 设为 `1`/`true`/`ON` 时，即使是动态库也强制从源码编译，而不下载预编译包。 | 未设置 |
| `ZLM_GIT` | 源码编译时使用的 ZLMediaKit 仓库地址。 | ZLMediaKit GitHub 官方仓库 |
| `ZLM_GIT_ZONE` | 设为 `gitee` 时，源码编译改从 Gitee 镜像拉取（ZLMediaKit 与 libsrtp）。 | 未设置 |

> 预编译产物的资源命名规则为 `zlmediakit_{branch}_{os}_{arch}_latest.{tar.gz|zip}`，其中 `os ∈ {linux, macos, windows}`、`arch ∈ {amd64, arm64}`（Windows 为 `.zip`，其余为 `.tar.gz`）。默认地址使用 GitHub 的 `releases/latest/download` 重定向，始终指向最新 release。

### 编译与测试

默认使用动态链接时，直接执行 `cargo build` 即可自动下载预编译的 ZLMediaKit 产物。如需本地源码编译，可先运行 `./build_zlm.sh`：

```shell
./build_zlm.sh   # 可选：本地克隆并编译 ZLMediaKit 到 ./ZLMediaKit/build/installer
cargo build
```

运行测试：

```shell
cargo test -p rszlm --lib
cargo test -p rszlm --lib --features webrtc,transcode
cargo test -p rszlm-tokio-async --lib --features webrtc
```

### features

- **链接方式（默认 `dynamic`）**

  - `dynamic`（默认）：

    ```toml
    rszlm = { version = "*" }
    ```

  - `static`（触发从源码静态编译 ZLMediaKit）：

    ```toml
    rszlm = { version = "*", features = ["static"] }
    ```

- **`webrtc`**：启用 WebRTC 推拉流与信令相关绑定

  ```toml
  rszlm = { version = "*", features = ["webrtc"] }
  ```

- **`transcode`**：启用 FFmpeg 转码封装（要求所链接的 ZLMediaKit 开启 `ENABLE_FFMPEG`，默认 `master` 预编译包除 Linux `noffmpeg` 变体外均包含 FFmpeg）

  ```toml
  rszlm = { version = "*", features = ["transcode"] }
  ```

## 异步与 Action 模式（`rszlm-tokio-async`）

`rszlm-tokio-async` 是 workspace 中基于 Tokio 的独立异步封装 crate，避免在 ZLMediaKit 事件回调线程中阻塞。在 `Cargo.toml` 中直接引入该 crate（支持转发 `static`、`webrtc`、`transcode` features 到 `rszlm`）：

```toml
rszlm-tokio-async = { version = "0.2" }
```

该 crate 提供三种异步接口。

1. **`rszlm_tokio_async::async_api`**
   - 一次性回调 `Future` 封装：`get_statistic`、`spawn_on_thread`、`spawn_on_thread_delay`、`http_request`、`http_download`、`media_start_send_rtp`、`rtp_server_connect`，以及 `webrtc` feature 下的 `get_answer_sdp`、`add_room_keeper`、`del_room_keeper`、`get_proxy_player_info`。
   - `get_proxy_player_info` 在进程内串行查询，避免不同播放器的结果错配。取消等待后，已提交的查询仍会保留播放器，直到原生回调返回。
   - 有界非阻塞帧流：`FrameStream`，通过 `try_send` 从媒体回调中转发解码帧。

2. **`rszlm_tokio_async::event`**
   - 引入 `EventAsyncExt` 后可在全局 `EVENTS` 上直接注册异步处理器。适合自行管理 ZLM 服务、只需要异步处理事件的应用。

3. **`rszlm_tokio_async::action`**
   - 单 Actor 运行时 `ZlmRuntime` / `ZlmHandle` / `ZlmAction` / `ZlmEvent`，在运行时内部统一管理 `ProxyPlayer`、`Pusher` 与 `RtpServer` 实例生命周期。
   - 运行时先注册钩子，再启动监听。绑定失败时恢复原有钩子。若本次启动已成功打开其他监听，回滚会调用全局 `stop_all_server()`，即使 `stop_servers_on_shutdown = false` 也会停止同一进程中的其他 ZLM 服务。共享进程可在外部管理监听，保持 `servers` 为空。
   - 取消 `start_proxy`、`start_pusher` 或 `open_rtp_server` 的等待后，Actor 会跳过尚未开始的创建，并在成功结果无法送达时释放新资源。结果已成功发送后，资源需由调用方显式停止或随运行时释放。
   - `try_dispatch` 在命令队列已满时返回 `ActionError::QueueFull`，在 Actor 停止接收命令时返回 `ActionError::RuntimeClosed`。需要等待队列腾出空间时可使用 `dispatch().await`。
   - 每个代理和推流实例最多暂存 `event_buffer` 个结果（最小 1）。Actor 校验实例 ID 后才向公共事件队列投递，已停止实例的迟到回调不会占用新实例的容量。已进入公共事件队列的事件仍按原顺序交付。
   - 通过 Actor 发起的统计和 SDP 请求共用 `action_buffer` 指定的并发上限（默认 256，最小 1）。达到上限时返回 `ActionError::TooManyOperations`。取消等待后，已提交的原生请求仍占用名额，直到回调返回或被释放。
   - `ZlmRuntime::shutdown()` 调用时立即发出独立的关闭信号，丢弃返回的 Future 也不会撤销关闭。Actor 优先处理关闭信号，未执行的排队命令会被丢弃。使用 `.await` 等待子任务取消和资源清理完成。若 Actor 被取消或发生 panic，运行时会清理全局回调并按配置停止服务，调用方会收到 `ActionError::ActorFailed`。
   - ZLMediaKit 全局事件（`ZlmEvent`）与高频日志（`LogMessage`）拆分到独立通道，均在 C 回调中通过非阻塞 `try_send` 投递。
   - 鉴权与 HTTP 钩子携带 `Send` 的 `Owned*Invoker` 应答器，可移入 `tokio::spawn` 异步处理；若业务未显式回复即丢弃，`Drop` 时会自动回复默认拒绝或错误状态码，避免请求挂起。

### 直接注册异步事件

初始化 ZLM 后，在开启了计时器的 Tokio 运行时内注册回调。以下函数接管 `/ping`，并在有媒体注册时输出流名称。

```rust
use rszlm_tokio_async::{
    event::MediaChangedEvent, rszlm::event::EVENTS,
    AsyncEventOptions, EventAsyncExt, EventRegistrationError,
};
use std::time::Duration;

async fn install_events() -> Result<(), EventRegistrationError> {
    let mut events = EVENTS.write().unwrap();
    events.on_media_changed_async(|event| async move {
        if let MediaChangedEvent::Regist(src) = event {
            println!("{}/{} registered", src.app, src.stream);
        }
    })?;
    events.with_async_options(AsyncEventOptions {
        max_concurrency: 32,
        timeout: Some(Duration::from_secs(3)),
    }).on_http_request_async(
        |req| req.url() == "/ping",
        |msg| async move {
            tokio::task::yield_now().await;
            msg.responder.respond_string(200, &[], "pong");
        },
    )
}
```

- 每个处理器默认最多并发 64 个任务，超时 10 秒。设置 `timeout: None` 可关闭超时。达到上限时丢弃新通知，不阻塞 ZLM 线程。处理器的完成顺序不保证与事件顺序相同。
- HTTP 匹配函数在原生线程同步执行，返回 `false` 时请求交回 ZLM。`on_media_not_found_async(close, handler)` 同步返回 `close`。路径改写仍使用同步的 `on_http_before_access`。
- 播放、推流、HTTP、RTSP 和 Shell 鉴权回调会收到拥有所有权的 `responder`。超时、取消或并发已满时，未应答的对象被释放并触发各自的默认回复，例如 HTTP 500。超时和取消依赖任务让出执行权，处理器应避免阻塞。
- 同一事件只保留最后注册的处理器。替换处理器、调用对应的 `clear_*` 或 `clear_all()` 会通知旧任务取消。不要跨 `.await` 持有 `EVENTS` 锁。
- 直接异步订阅和 `ZlmRuntime` 互斥。启动 Actor 前先清除直接异步订阅，切回直接订阅前先等待 Actor 关闭。关闭 Tokio 运行时前也应清除对应订阅。

### Actor 运行时

基本用法（完整示例见 [examples/server/src/main.rs](examples/server/src/main.rs)）：

```rust,no_run
use rszlm_tokio_async::action::{
    EnvInitConfig, HookSubscriptions, ProxyConfig, RuntimeConfig, ServerConfig, StreamKey,
    ZlmEvent, ZlmRuntime,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut runtime = ZlmRuntime::start(RuntimeConfig {
        env_init: Some(EnvInitConfig {
            thread_num: Some(4),
            ..Default::default()
        }),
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
        ..Default::default()
    })?;

    let handle = runtime.handle();
    let mut events = runtime.take_events().expect("events receiver");

    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            match event {
                ZlmEvent::MediaNotFound { info, .. } => {
                    let h = handle.clone();
                    let key = StreamKey::new(info.vhost, info.app, info.stream);
                    tokio::spawn(async move {
                        let _ = h.start_proxy(key, "rtsp://127.0.0.1:554/live/test", ProxyConfig::default()).await;
                    });
                }
                ZlmEvent::MediaNoReader(src) => {
                    let h = handle.clone();
                    let key = StreamKey::new(src.vhost, src.app, src.stream);
                    tokio::spawn(async move {
                        let _ = h.stop_proxy(key).await;
                    });
                }
                ZlmEvent::HttpRequest { request, responder, .. } => {
                    if request.url.starts_with("/test") {
                        responder.respond_string(200, &[("Content-Type", "text/plain")], "hello world");
                    }
                }
                _ => {}
            }
        }
    });

    tokio::signal::ctrl_c().await?;
    runtime.shutdown().await?;
    Ok(())
}
```

> 若直接使用底层 `rszlm::event::EVENTS` 回调，借用句柄（`MediaInfo`、`SockInfo`、`MediaSource`、`Parser`、`RecordInfo`）可通过 `.to_snapshot()` 生成可跨线程传递的拥有所有权快照，借用应答器（`AuthInvoker`、`PublishAuthInvoker`、`HttpResponseInvoker`、`HttpAccessPathInvoker`、`RtspAuthInvoker`、`RtspGetRealmInvoker`）可通过 `.to_owned()` 转为 `Owned*Invoker`。

### examples

- `cargo run -p tokio-async -- --once`：完整演示 `rszlm-tokio-async` 的 `ZlmRuntime`（HTTP/鉴权钩子、RTP 服务管理、日志隔离）与 `async_api`（`spawn_on_thread`、`http_request`、`FrameStream`）自包含示例（不加 `--once` 则监听 `8080`/`8554`/`19350` 等待 `Ctrl-C`）
- `cargo run -p server`：基于 `rszlm-tokio-async`（`ZlmRuntime` + `axum`）的流媒体按需拉流与 HTTP 代理示例
- `cargo run -p mp4`：`Mp4ProxyPlayer` 点播代理示例
- `cargo run -p rtp`：GB28181 RTP 收流与 PS-RTP 级联转发示例
- `cargo run -p gst`：GStreamer 采帧推流示例（[需要安装 `gstreamer` 相关依赖](https://gstreamer.freedesktop.org/documentation/installing/on-linux.html?gi-language=c)）

参考

- [ZLMediaKit](https://github.com/ZLMediaKit/ZLMediaKit)
- [rust-bindgen](https://github.com/rust-lang/rust-bindgen)
- [ZLMediaKit-Build](https://github.com/BenLocal/ZLMediaKit-Build)
