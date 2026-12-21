//! Low-latency remote screen & single-window streaming + input control.
//!
//! Spawns the native `dimo-screen-helper` on demand when an authenticated companion connects to
//! `/api/v1/remote-screen/ws`, streams hardware-encoded H.264 Annex-B frames with latest-frame-wins
//! backpressure, and forwards normalized pointer/keyboard events to the helper's stdin.

use std::{
    path::PathBuf,
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use application::ConversationRepository;
use axum::{
    Json,
    extract::{
        Extension, Query, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};
use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::mpsc,
};

use crate::{AuthenticatedCredential, runtime::ServerState};

const PACKET_MAGIC: [u8; 2] = *b"DS";
const PACKET_HEADER_LEN: usize = 26;
const MAX_FRAME_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;
const FRAME_QUEUE_CAPACITY: usize = 2;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StreamQuery {
    pub source_kind: Option<String>,
    pub source_id: Option<String>,
    pub max_width: Option<u32>,
    pub fps: Option<u32>,
    pub bitrate: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestPermissionsBody {
    pub permission: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteScreenErrorBody {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PacketHeader {
    version: u8,
    codec: u8,
    flags: u8,
    width: u16,
    height: u16,
    seq: u32,
    timestamp_ms: u64,
    payload_len: usize,
}

impl PacketHeader {
    fn parse(buf: &[u8; PACKET_HEADER_LEN]) -> Result<Self, &'static str> {
        if buf[0..2] != PACKET_MAGIC {
            return Err("invalid remote screen packet magic");
        }
        let version = buf[2];
        if version != 1 {
            return Err("unsupported remote screen packet version");
        }
        let codec = buf[3];
        let flags = buf[4];
        let width = u16::from_be_bytes([buf[6], buf[7]]);
        let height = u16::from_be_bytes([buf[8], buf[9]]);
        let seq = u32::from_be_bytes([buf[10], buf[11], buf[12], buf[13]]);
        let timestamp_ms = u64::from_be_bytes([
            buf[14], buf[15], buf[16], buf[17], buf[18], buf[19], buf[20], buf[21],
        ]);
        let payload_len = u32::from_be_bytes([buf[22], buf[23], buf[24], buf[25]]) as usize;
        if payload_len == 0 || payload_len > MAX_FRAME_PAYLOAD_BYTES {
            return Err("remote screen frame payload out of bounds");
        }
        Ok(Self {
            version,
            codec,
            flags,
            width,
            height,
            seq,
            timestamp_ms,
            payload_len,
        })
    }

    fn is_keyframe(&self) -> bool {
        (self.flags & 1) != 0
    }
}

fn has_remote_screen_scope(credential: &AuthenticatedCredential) -> bool {
    credential.allows("application.call")
        || credential.allows("conversation.attach")
        || credential.allows("host.admin")
}

fn helper_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "dimo-screen-helper.exe"
    } else {
        "dimo-screen-helper"
    }
}

fn helper_command(helper: &PathBuf) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(helper);
    #[cfg(target_os = "windows")]
    {
        cmd.env(
            utils::ui_locale::SYSTEM_LOCALE_ENV,
            utils::ui_locale::UiLocale::current().pick("en", "zh-CN"),
        );
        // CREATE_NO_WINDOW (0x08000000) prevents flashing a console window on Windows Desktop
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

fn resolve_helper_binary() -> Option<PathBuf> {
    if let Ok(env_path) = std::env::var("DIMO_SCREEN_HELPER") {
        let p = PathBuf::from(env_path.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    let bin_name = helper_binary_name();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(bin_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_candidates = if cfg!(target_os = "windows") {
        vec![
            PathBuf::from("electron/resources/bin/dimo-screen-helper.exe"),
            PathBuf::from("tools/dimo-screen-helper-win/target/release/dimo-screen-helper.exe"),
            manifest_dir.join("../../electron/resources/bin/dimo-screen-helper.exe"),
            manifest_dir.join("../../tools/dimo-screen-helper-win/target/release/dimo-screen-helper.exe"),
        ]
    } else {
        vec![
            PathBuf::from("tools/dimo-screen-helper/dimo-screen-helper"),
            PathBuf::from("electron/resources/bin/dimo-screen-helper"),
            manifest_dir.join("../../tools/dimo-screen-helper/dimo-screen-helper"),
            manifest_dir.join("../../electron/resources/bin/dimo-screen-helper"),
        ]
    };
    for candidate in workspace_candidates {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn clamped_stream_params(query: &StreamQuery) -> (String, Option<String>, u32, u32, u32) {
    let source_kind = match query.source_kind.as_deref() {
        Some("window") => "window".to_string(),
        _ => "display".to_string(),
    };
    let source_id = query
        .source_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let max_width = query.max_width.unwrap_or(1920).clamp(320, 3840);
    let fps = query.fps.unwrap_or(90).clamp(15, 120);
    let bitrate = query.bitrate.unwrap_or(10_000_000).clamp(500_000, 30_000_000);
    (source_kind, source_id, max_width, fps, bitrate)
}

pub(crate) async fn list_sources_handler<R>(
    State(_state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
) -> Response
where
    R: ConversationRepository + Send + Sync + 'static,
{
    if !has_remote_screen_scope(&credential) {
        return (
            StatusCode::FORBIDDEN,
            Json(RemoteScreenErrorBody {
                code: "forbidden".to_string(),
                message: "device lacks remote screen permission".to_string(),
            }),
        )
            .into_response();
    }

    let Some(helper) = resolve_helper_binary() else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(RemoteScreenErrorBody {
                code: "helper_unavailable".to_string(),
                message: "dimo-screen-helper binary is not installed on this host".to_string(),
            }),
        )
            .into_response();
    };

    let output = match tokio::time::timeout(
        Duration::from_secs(6),
        helper_command(&helper).arg("--list-sources").output(),
    )
    .await
    {
        Ok(Ok(out)) if out.status.success() => out,
        Ok(Ok(out)) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(RemoteScreenErrorBody {
                    code: "helper_failed".to_string(),
                    message: if err.is_empty() {
                        "failed to enumerate displays and windows".to_string()
                    } else {
                        err
                    },
                }),
            )
                .into_response();
        }
        Ok(Err(err)) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(RemoteScreenErrorBody {
                    code: "helper_spawn_failed".to_string(),
                    message: format!("failed to launch dimo-screen-helper: {err}"),
                }),
            )
                .into_response();
        }
        Err(_) => {
            return (
                StatusCode::GATEWAY_TIMEOUT,
                Json(RemoteScreenErrorBody {
                    code: "helper_timeout".to_string(),
                    message: "timed out enumerating displays and windows".to_string(),
                }),
            )
                .into_response();
        }
    };

    match serde_json::from_slice::<serde_json::Value>(&output.stdout) {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(RemoteScreenErrorBody {
                code: "invalid_helper_output".to_string(),
                message: format!("invalid JSON from dimo-screen-helper: {err}"),
            }),
        )
            .into_response(),
    }
}

pub(crate) async fn request_permissions_handler<R>(
    State(_state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    body: Option<Json<RequestPermissionsBody>>,
) -> Response
where
    R: ConversationRepository + Send + Sync + 'static,
{
    if !has_remote_screen_scope(&credential) {
        return (
            StatusCode::FORBIDDEN,
            Json(RemoteScreenErrorBody {
                code: "forbidden".to_string(),
                message: "device lacks remote screen permission".to_string(),
            }),
        )
            .into_response();
    }

    let Some(helper) = resolve_helper_binary() else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(RemoteScreenErrorBody {
                code: "helper_unavailable".to_string(),
                message: "dimo-screen-helper binary is not installed on this host".to_string(),
            }),
        )
            .into_response();
    };

    let scope = match body.and_then(|Json(b)| b.permission).as_deref() {
        Some("screen") => "screen",
        Some("accessibility") => "accessibility",
        _ => "all",
    };

    let output = match tokio::time::timeout(
        Duration::from_secs(6),
        helper_command(&helper)
            .arg("--request-permissions")
            .arg("--permission")
            .arg(scope)
            .output(),
    )
    .await
    {
        Ok(Ok(out)) if out.status.success() => out,
        Ok(Ok(out)) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(RemoteScreenErrorBody {
                    code: "helper_failed".to_string(),
                    message: if err.is_empty() {
                        "failed to request screen permissions".to_string()
                    } else {
                        err
                    },
                }),
            )
                .into_response();
        }
        Ok(Err(err)) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(RemoteScreenErrorBody {
                    code: "helper_spawn_failed".to_string(),
                    message: format!("failed to launch dimo-screen-helper: {err}"),
                }),
            )
                .into_response();
        }
        Err(_) => {
            return (
                StatusCode::GATEWAY_TIMEOUT,
                Json(RemoteScreenErrorBody {
                    code: "helper_timeout".to_string(),
                    message: "timed out requesting screen permissions".to_string(),
                }),
            )
                .into_response();
        }
    };

    match serde_json::from_slice::<serde_json::Value>(&output.stdout) {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(RemoteScreenErrorBody {
                code: "invalid_helper_output".to_string(),
                message: format!("invalid JSON from dimo-screen-helper: {err}"),
            }),
        )
            .into_response(),
    }
}

pub(crate) async fn ws_stream_handler<R>(
    ws: WebSocketUpgrade,
    State(_state): State<Arc<ServerState<R>>>,
    Extension(credential): Extension<AuthenticatedCredential>,
    Query(query): Query<StreamQuery>,
) -> Response
where
    R: ConversationRepository + Send + Sync + 'static,
{
    if !has_remote_screen_scope(&credential) {
        return (
            StatusCode::FORBIDDEN,
            Json(RemoteScreenErrorBody {
                code: "forbidden".to_string(),
                message: "device lacks remote screen permission".to_string(),
            }),
        )
            .into_response();
    }

    let Some(helper) = resolve_helper_binary() else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(RemoteScreenErrorBody {
                code: "helper_unavailable".to_string(),
                message: "dimo-screen-helper binary is not installed on this host".to_string(),
            }),
        )
            .into_response();
    };

    ws.on_upgrade(move |socket| run_remote_screen_session(socket, helper, query))
}

async fn run_remote_screen_session(socket: WebSocket, helper: PathBuf, query: StreamQuery) {
    let (source_kind, source_id, max_width, fps, bitrate) = clamped_stream_params(&query);
    let mut cmd = helper_command(&helper);
    cmd.arg("--stream")
        .arg("--source-kind")
        .arg(&source_kind)
        .arg("--max-width")
        .arg(max_width.to_string())
        .arg("--fps")
        .arg(fps.to_string())
        .arg("--bitrate")
        .arg(bitrate.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(id) = source_id {
        cmd.arg("--source-id").arg(id);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            tracing::warn!(error = %err, "failed to spawn dimo-screen-helper");
            return;
        }
    };

    let Some(mut helper_stdin) = child.stdin.take() else {
        return;
    };
    let Some(mut helper_stdout) = child.stdout.take() else {
        return;
    };

    let (mut ws_tx, mut ws_rx) = socket.split();
    let (frame_tx, mut frame_rx) = mpsc::channel::<Vec<u8>>(FRAME_QUEUE_CAPACITY);
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<String>(32);
    let (stdin_tx, mut stdin_rx) = mpsc::channel::<String>(64);

    // Task 0: Serialize all newline-delimited JSON commands to helper stdin (input + keyframe recovery).
    let stdin_handle = tokio::spawn(async move {
        while let Some(line) = stdin_rx.recv().await {
            let mut buf = Vec::with_capacity(line.len() + 1);
            buf.extend_from_slice(line.as_bytes());
            buf.push(b'\n');
            if helper_stdin.write_all(&buf).await.is_err() {
                break;
            }
            let _ = helper_stdin.flush().await;
        }
    });

    // Task 1: Read length-prefixed binary H.264 frames (codec=1) and JSON control events (codec=2)
    // from helper stdout.
    // Dependency-aware backpressure: if a P-frame is dropped due to transport saturation,
    // immediately request a fresh IDR keyframe and drop broken subsequent P-frames until
    // the IDR arrives — eliminating multi-second H.264 decode stalls.
    let keyframe_stdin_tx = stdin_tx.clone();
    let ctrl_from_helper_tx = ctrl_tx.clone();
    let reader_handle = tokio::spawn(async move {
        let mut header_buf = [0u8; PACKET_HEADER_LEN];
        let mut waiting_for_keyframe = false;
        let mut last_kf_req = tokio::time::Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(tokio::time::Instant::now);
        loop {
            if helper_stdout.read_exact(&mut header_buf).await.is_err() {
                break;
            }
            let Ok(header) = PacketHeader::parse(&header_buf) else {
                break;
            };
            let mut packet = vec![0u8; PACKET_HEADER_LEN + header.payload_len];
            packet[..PACKET_HEADER_LEN].copy_from_slice(&header_buf);
            if helper_stdout
                .read_exact(&mut packet[PACKET_HEADER_LEN..])
                .await
                .is_err()
            {
                break;
            }
            if header.codec == 2 {
                if let Ok(text) = std::str::from_utf8(&packet[PACKET_HEADER_LEN..]) {
                    let _ = ctrl_from_helper_tx.try_send(text.to_string());
                }
                continue;
            }
            if header.is_keyframe() {
                waiting_for_keyframe = false;
                if frame_tx.send(packet).await.is_err() {
                    break;
                }
            } else {
                if waiting_for_keyframe {
                    continue;
                }
                if frame_tx.try_send(packet).is_err() {
                    waiting_for_keyframe = true;
                    if last_kf_req.elapsed() >= Duration::from_millis(250) {
                        last_kf_req = tokio::time::Instant::now();
                        let _ = keyframe_stdin_tx.try_send(r#"{"type":"requestKeyFrame"}"#.to_string());
                    }
                }
            }
        }
    });

    // Task 2: Forward frames & control replies (e.g. pong) to the WebSocket sink.
    let writer_handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                Some(ctrl) = ctrl_rx.recv() => {
                    if ws_tx.send(Message::Text(ctrl.into())).await.is_err() {
                        break;
                    }
                }
                Some(frame) = frame_rx.recv() => {
                    if ws_tx.send(Message::Binary(frame.into())).await.is_err() {
                        break;
                    }
                }
                else => break,
            }
        }
    });

    // Task 3: Receive input events & pings from phone and forward to helper stdin.
    while let Some(Ok(msg)) = ws_rx.next().await {
        match msg {
            Message::Text(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
                    && val.get("type").and_then(|v| v.as_str()) == Some("ping")
                {
                    let ts = val.get("ts").and_then(|v| v.as_u64()).unwrap_or(0);
                    let pong = format!(r#"{{"type":"pong","ts":{ts}}}"#);
                    let _ = ctrl_tx.try_send(pong);
                    continue;
                }
                if stdin_tx.send(trimmed.to_string()).await.is_err() {
                    break;
                }
            }
            Message::Ping(_) => {}
            Message::Close(_) => break,
            _ => {}
        }
    }

    reader_handle.abort();
    writer_handle.abort();
    stdin_handle.abort();
    let _ = child.kill().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_packet_header_validates_magic_and_length() {
        let mut buf = [0u8; PACKET_HEADER_LEN];
        buf[0] = b'D';
        buf[1] = b'S';
        buf[2] = 1;
        buf[3] = 1;
        buf[4] = 1;
        buf[6..8].copy_from_slice(&1280u16.to_be_bytes());
        buf[8..10].copy_from_slice(&720u16.to_be_bytes());
        buf[10..14].copy_from_slice(&42u32.to_be_bytes());
        buf[14..22].copy_from_slice(&1_700_000_000_000u64.to_be_bytes());
        buf[22..26].copy_from_slice(&4096u32.to_be_bytes());

        let parsed = PacketHeader::parse(&buf).expect("valid header");
        assert_eq!(parsed.version, 1);
        assert_eq!(parsed.codec, 1);
        assert!(parsed.is_keyframe());
        assert_eq!(parsed.width, 1280);
        assert_eq!(parsed.height, 720);
        assert_eq!(parsed.seq, 42);
        assert_eq!(parsed.payload_len, 4096);

        buf[0] = b'X';
        assert!(PacketHeader::parse(&buf).is_err());
    }

    #[test]
    fn clamped_stream_params_enforces_safe_bounds() {
        let query = StreamQuery {
            source_kind: Some("window".into()),
            source_id: Some(" 1234 ".into()),
            max_width: Some(99999),
            fps: Some(2),
            bitrate: Some(999_999_999),
        };
        let (kind, id, w, fps, br) = clamped_stream_params(&query);
        assert_eq!(kind, "window");
        assert_eq!(id.as_deref(), Some("1234"));
        assert_eq!(w, 3840);
        assert_eq!(fps, 15);
        assert_eq!(br, 30_000_000);
    }
}
