# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

`rszlm` is a Rust binding for [ZLMediaKit](https://github.com/ZLMediaKit/ZLMediaKit) (a C/C++ streaming media server). The root `Cargo.toml` is a virtual Cargo workspace: `rszlm/` is the safe high-level API crate, `rszlm-sys/` is the raw FFI/bindgen layer, `rszlm-tokio-async/` provides Tokio async wrappers (`async_api`) and the `ZlmRuntime` Actor runtime (`action`), and `examples/*` are runnable demos.

## Build & run

```bash
./build_zlm.sh                 # clone + cmake-build ZLMediaKit into ./ZLMediaKit/build/installer (with WEBRTC)
cargo build                    # build workspace default-members: rszlm-sys, rszlm, rszlm-tokio-async (uses .cargo/config.toml -> ZLM_DIR)
cargo build -p rszlm-sys       # build just the FFI crate (regenerates bindings)
cargo run -p server            # run an example (also: tokio-async, mp4, rtp, gst)
```

- **bindgen requires `Clang`/libclang** to be installed (it parses `mk_mediakit.h`).
- Unit/integration tests for `rszlm` live in `rszlm/src/*_test.rs`; run `cargo test -p rszlm --lib` (and `cargo test -p rszlm --lib --features webrtc,transcode` to cover `webrtc_test` and `transcode_test`). Async runtime tests live in `rszlm-tokio-async/src/async_test.rs`; run `cargo test -p rszlm-tokio-async --lib` (and `--features webrtc`). (`doctest = false` on `rszlm-sys`.)
- `.cargo/config.toml` sets `ZLM_RELEASE_URL` to the latest `ZLMediaKit-Build` release (`ZLM_DIR` is commented out by default, and can be uncommented to use a local `./build_zlm.sh` install). For dynamic linking the runtime must find `libmk_api.{so,dylib,dll}` (copied into `target/<profile>/deps` by `build.rs`, or found in `ZLM_DIR/bin`).

## How `rszlm-sys/build.rs` acquires ZLMediaKit (the central build concept)

The build script picks a ZLMediaKit source in strict priority order — read it before touching build/link behavior:

1. **`ZLM_DIR` set** → use that prebuilt install directly (`include/`, `lib/`, `bin/`). Highest priority; skips everything else. This is the committed default (`.cargo/config.toml`).
2. **dynamic build, `ZLM_DIR` unset** → download a prebuilt release archive from `ZLM_RELEASE_URL`, extract to `OUT_DIR/zlm-install`. Pure-Rust (`ureq`/`flate2`/`tar`/`zip`) — no `curl`/`tar`/`unzip` subprocess.
3. **static build, or `ZLM_BUILD_FROM_SOURCE=1`** → `git clone` + cmake-build ZLMediaKit from source.

**Prebuilt download is dynamic-only**: the release archive exposes the C API only via `libmk_api.so` (the `mk_*` symbols are not in any bundled `.a`), so `static` builds can never use it — they fall through to a source build. With `webrtc`, the source path also builds libsrtp from source.

### Build-time environment variables

| Var | Effect | Default |
|---|---|---|
| `ZLM_DIR` | Use a prebuilt install dir (supports `${VAR}` expansion). Wins over everything. | commented out in `.cargo/config.toml` |
| `ZLM_RELEASE_URL` | Base URL (asset name appended) or full `.tar.gz`/`.zip` URL of the prebuilt release. | GitHub `releases/latest/download` (also set in `.cargo/config.toml`) |
| `ZLM_BRANCH` | Branch variant in the asset name `zlmediakit_<branch>_<os>_<arch>_latest`. | `master` |
| `ZLM_BUILD_FROM_SOURCE` | `1`/`true`/`ON` forces source build even for dynamic. | unset |
| `ZLM_GIT` / `ZLM_GIT_ZONE` | Source-build repo URL / `gitee` mirror. | ZLMediaKit GitHub |

## Cargo features

- `static` (vs default dynamic) and `webrtc`. Defined on both `rszlm` and `rszlm-sys`; the `rszlm` features just re-export `rszlm-sys/{static,webrtc}`.
- `transcode` (rszlm-only, no rszlm-sys counterpart): gates `rszlm/src/transcode.rs`. The symbols only exist when ZLMediaKit was built with `ENABLE_FFMPEG` (no stubs otherwise) — the default `master` prebuilt downloads include FFmpeg (except Linux `*_noffmpeg` variants), so the feature is default-off and requires an FFmpeg-enabled ZLM build. `cargo build -p rszlm --features transcode` compiles the rlib without linking, so it works as a compile check regardless.
- `rszlm-tokio-async` (separate workspace crate): re-exports `rszlm` (`pub use rszlm`), enables `async_api` (one-shot `oneshot`/channel async wrappers and `FrameStream`) and `action` (`ZlmRuntime` / `ZlmHandle` / `ZlmAction` / `ZlmEvent` actor runtime), and forwards optional `static`/`webrtc`/`transcode` features to `rszlm`. `examples/server` depends on `rszlm-tokio-async`.
- All examples now use default (dynamic) ZLM linking — the old "examples force static+webrtc onto workspace checks" gotcha no longer applies.
- The `gst` example additionally needs system GStreamer (`gstreamer-app-1.0.pc`, i.e. `libgstreamer-plugins-base1.0-dev`).

## Code architecture

**`rszlm-sys`** is `include!(concat!(env!("OUT_DIR"), "/bindings.rs"))` — nothing but bindgen output (with non-standard-naming lints allowed). All real logic is `build.rs`.

**`rszlm`** wraps the raw `mk_*` C API into safe types. The pattern is consistent across `init`/`media`/`mpeg`/`player`/`pusher`/`recorder`/`server`/`event`/`frame`/`obj`/`httpclient`/`tcp`/`thread`/`util`/`webrtc`/`transcode`:

- Each opaque C handle (`mk_*`) is wrapped in a newtype struct; `Drop` calls the matching `mk_*_release`. Config objects use a builder (`EnvInitBuilder`, `ProxyPlayerBuilder`, `RtpServerBuilder`, …).
- **C callback → Rust closure bridge** (the key unsafe idiom): a `Box<dyn FnMut/Fn>` is leaked to a raw `*mut c_void` via the `box_to_mut_void_ptr!` macro and passed as the C `user_data`; an `extern "C"` trampoline recovers it with `std::mem::transmute` and invokes it, always wrapped in `crate::ffi_guard` (no panics across FFI). The matching `on_user_data_free` deleter is generated by the `crate::free_boxed_cb!` macro (lib.rs). See `server.rs::on_rtp_server_*` for the canonical example. C APIs whose callback lacks a `user_data` pointer need special bridges — thread-local slots for synchronous callbacks (`server.rs::rtp_get_info`, `webrtc.rs::list_rooms`) or a global FIFO for asynchronous ones (`webrtc.rs::get_proxy_player_info`); check the ZLM C++ source for sync/async before choosing.
- String marshalling goes through the `lib.rs` macros `const_str_to_ptr!` (Rust→`CString`) and `const_ptr_to_string!` (C `char*`→`String`).
- **Entry point:** `EnvInitBuilder::…::build()` calls `mk_env_init` and must run before any server/media use. `init::EnvIni::global()` holds the global ZLM ini config.
- **Events:** `event::EVENTS` is the global hub — register `on_media_*` / `on_http_*` / `on_record_*` / `on_rtsp_*` callbacks on it (calls `mk_events_listen`). Borrowed callback handles (`MediaInfo<'a>`, `SockInfo<'a>`, `MediaSource<'a>`, `Parser<'a>`, `RecordInfo<'a>`) provide `.to_snapshot()` for owned `Send + Sync + 'static` copies, and borrowed invokers (`AuthInvoker`, `PublishAuthInvoker`, `HttpResponseInvoker`, `HttpAccessPathInvoker`, `RtspAuthInvoker`, `RtspGetRealmInvoker`) provide `.to_owned()` for `Send` cross-thread responders that auto-reply on drop.
- `DEFAULT_VHOST = "__defaultVhost__"` is ZLMediaKit's default vhost; reuse the const rather than the literal.
