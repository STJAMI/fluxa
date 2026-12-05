//! Firefox WebExtension Native Messaging wire protocol (`fluxa-host`).
//! Blueprint §3, §6, §11:
//! - 32-bit little-endian length-prefixed JSON over stdin/stdout.
//! - Strict schema and URL validation.
//! - Forwards messages to `fluxa-core` over the local Windows Named Pipe (`\\.\pipe\fluxa-core-ipc`)
//!   and auto-launches `fluxa.exe --background` if the core is not yet running.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use fluxa_common::{
    brand::{APP_NAME, APP_VERSION, NAMED_PIPE_PATH, NATIVE_HOST_NAME},
    ExtensionToHostMessage, FluxaError, FluxaResult, HostToExtensionMessage,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ClientOptions;

/// Maximum allowed Native Messaging frame size (1 MiB) to prevent memory exhaustion.
pub use fluxa_common::{validate_extension_message, MAX_NATIVE_MESSAGE_BYTES};

/// Resolves the Firefox Native Messaging manifest path corresponding to `host_exe_path`
/// (honoring `portable.flag` beside `host_exe_path` or `%APPDATA%\Fluxa\native-messaging`).
pub fn resolve_manifest_path_for_host_exe(host_exe_path: &Path) -> PathBuf {
    let exe_dir = host_exe_path.parent().unwrap_or_else(|| Path::new("."));
    let (data_dir, _) = fluxa_core::resolve_data_directory_for_exe(exe_dir);
    data_dir
        .join("native-messaging")
        .join(format!("{NATIVE_HOST_NAME}.json"))
}

/// Writes the UTF-8-without-BOM Firefox Native Messaging manifest for `host_exe_path` to
/// `manifest_path` (used by `--register-native-host` and offline manifest encoding tests).
pub fn write_native_host_manifest_for_exe(
    host_exe_path: &Path,
    manifest_path: &Path,
) -> FluxaResult<()> {
    fluxa_core::write_firefox_native_host_manifest(host_exe_path, manifest_path)
}

/// Writes the UTF-8-without-BOM Firefox Native Messaging manifest and registers
/// `HKCU\Software\Mozilla\NativeMessagingHosts\com.fluxa.host` for `host_exe_path`.
pub fn register_native_host_for_exe(host_exe_path: &Path) -> FluxaResult<PathBuf> {
    let manifest_path = resolve_manifest_path_for_host_exe(host_exe_path);
    fluxa_core::register_firefox_native_host(host_exe_path, &manifest_path)?;
    Ok(manifest_path)
}

/// Removes `HKCU\Software\Mozilla\NativeMessagingHosts\com.fluxa.host` and deletes the
/// manifest file associated with `host_exe_path`.
pub fn unregister_native_host_for_exe(host_exe_path: &Path) -> FluxaResult<()> {
    let manifest_path = resolve_manifest_path_for_host_exe(host_exe_path);
    fluxa_core::unregister_firefox_native_host(&manifest_path)
}

/// Reads a single 32-bit length-prefixed Native Messaging JSON frame from `reader`.
pub fn read_native_frame<R: Read>(reader: &mut R) -> FluxaResult<Option<ExtensionToHostMessage>> {
    let mut len_bytes = [0u8; 4];
    match reader.read_exact(&mut len_bytes) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(FluxaError::Io(e.to_string())),
    }

    let len = u32::from_le_bytes(len_bytes) as usize;
    if len == 0 || len > MAX_NATIVE_MESSAGE_BYTES {
        return Err(FluxaError::SecurityViolation(format!(
            "Invalid Native Messaging frame length: {len}"
        )));
    }

    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;

    let msg: ExtensionToHostMessage = serde_json::from_slice(&payload)
        .map_err(|e| FluxaError::Protocol(format!("Invalid extension JSON message: {e}")))?;
    validate_extension_message(&msg)?;
    Ok(Some(msg))
}

/// Writes a single 32-bit length-prefixed Native Messaging JSON frame to `writer`.
pub fn write_native_frame<W: Write>(
    writer: &mut W,
    msg: &HostToExtensionMessage,
) -> FluxaResult<()> {
    let json =
        serde_json::to_vec(msg).map_err(|e| FluxaError::Protocol(e.to_string()))?;
    let len = json.len() as u32;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&json)?;
    writer.flush()?;
    Ok(())
}

const ERROR_FILE_NOT_FOUND_CODE: i32 = 2;
const ERROR_PIPE_BUSY_CODE: i32 = 231;

/// Opens the Fluxa IPC named pipe client, retrying on `ERROR_PIPE_BUSY` (OS error 231)
/// with short exponential backoff up to ~2 seconds before failing.
async fn open_pipe_with_busy_retry(
    pipe_path: &str,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let mut delay_ms = 15u64;
    loop {
        match ClientOptions::new().open(pipe_path) {
            Ok(client) => return Ok(client),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY_CODE) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(e);
                }
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                delay_ms = (delay_ms.saturating_mul(2)).min(100);
            }
            Err(e) => return Err(e),
        }
    }
}

/// Forwards an `ExtensionToHostMessage` to the running `fluxa` core over the Windows Named Pipe,
/// launching `fluxa.exe --background` if the pipe is not yet open.
pub async fn forward_to_core_over_pipe(
    msg: &ExtensionToHostMessage,
) -> FluxaResult<HostToExtensionMessage> {
    let pipe_path = std::env::var("FLUXA_IPC_PIPE").unwrap_or_else(|_| NAMED_PIPE_PATH.to_string());
    forward_to_core_over_pipe_path(msg, &pipe_path).await
}

/// Forwards an `ExtensionToHostMessage` to a specific named pipe path.
pub async fn forward_to_core_over_pipe_path(
    msg: &ExtensionToHostMessage,
    pipe_path: &str,
) -> FluxaResult<HostToExtensionMessage> {
    if let ExtensionToHostMessage::Ping = msg {
        if let Ok(mut client) = open_pipe_with_busy_retry(pipe_path).await {
            let mut line = serde_json::to_string(msg).map_err(|e| FluxaError::Protocol(e.to_string()))?;
            line.push('\n');
            if client.write_all(line.as_bytes()).await.is_ok() && client.flush().await.is_ok() {
                let mut reader = BufReader::new(client);
                let mut resp_line = String::new();
                if reader.read_line(&mut resp_line).await.is_ok() {
                    if let Ok(reply) = serde_json::from_str::<HostToExtensionMessage>(resp_line.trim()) {
                        return Ok(reply);
                    }
                }
            }
        }
        return Ok(HostToExtensionMessage::StatusAck {
            ok: true,
            app_name: APP_NAME.to_string(),
            version: APP_VERSION.to_string(),
            connected: false,
            active_downloads: 0,
        });
    }

    if let ExtensionToHostMessage::Handshake { .. } = msg {
        if let Ok(mut client) = open_pipe_with_busy_retry(pipe_path).await {
            let mut line = serde_json::to_string(msg).map_err(|e| FluxaError::Protocol(e.to_string()))?;
            line.push('\n');
            if client.write_all(line.as_bytes()).await.is_ok() && client.flush().await.is_ok() {
                let mut reader = BufReader::new(client);
                let mut resp_line = String::new();
                if reader.read_line(&mut resp_line).await.is_ok() {
                    if let Ok(reply) = serde_json::from_str::<HostToExtensionMessage>(resp_line.trim()) {
                        return Ok(reply);
                    }
                }
            }
            return Ok(HostToExtensionMessage::HandshakeAck {
                ok: true,
                app_name: APP_NAME.to_string(),
                host_version: APP_VERSION.to_string(),
                core_running: true,
            });
        }
        return Ok(HostToExtensionMessage::HandshakeAck {
            ok: true,
            app_name: APP_NAME.to_string(),
            host_version: APP_VERSION.to_string(),
            core_running: false,
        });
    }

    // Passive background notifications (`SniffedMedia`, `GetTabMedia`) must NEVER auto-launch
    // `fluxa.exe` when the desktop app is not running.
    if matches!(msg, ExtensionToHostMessage::SniffedMedia(_)) {
        if let Ok(mut client) = open_pipe_with_busy_retry(pipe_path).await {
            let mut line =
                serde_json::to_string(msg).map_err(|e| FluxaError::Protocol(e.to_string()))?;
            line.push('\n');
            if client.write_all(line.as_bytes()).await.is_ok() && client.flush().await.is_ok() {
                let mut reader = BufReader::new(client);
                let mut resp_line = String::new();
                if reader.read_line(&mut resp_line).await.is_ok() {
                    if let Ok(reply) =
                        serde_json::from_str::<HostToExtensionMessage>(resp_line.trim())
                    {
                        return Ok(reply);
                    }
                }
            }
        }
        return Ok(HostToExtensionMessage::DownloadAccepted {
            ok: true,
            download_id: "ignored_core_offline".into(),
        });
    }

    if let ExtensionToHostMessage::GetTabMedia { tab_id } = msg {
        if let Ok(mut client) = open_pipe_with_busy_retry(pipe_path).await {
            let mut line =
                serde_json::to_string(msg).map_err(|e| FluxaError::Protocol(e.to_string()))?;
            line.push('\n');
            if client.write_all(line.as_bytes()).await.is_ok() && client.flush().await.is_ok() {
                let mut reader = BufReader::new(client);
                let mut resp_line = String::new();
                if reader.read_line(&mut resp_line).await.is_ok() {
                    if let Ok(reply) =
                        serde_json::from_str::<HostToExtensionMessage>(resp_line.trim())
                    {
                        return Ok(reply);
                    }
                }
            }
        }
        return Ok(HostToExtensionMessage::TabMediaList {
            ok: true,
            tab_id: *tab_id,
            items: Vec::new(),
        });
    }

    let spawn_in_background = !matches!(msg, ExtensionToHostMessage::OpenApp);
    let mut pipe = match open_pipe_with_busy_retry(pipe_path).await {
        Ok(client) => client,
        Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND_CODE) => {
            try_spawn_core(spawn_in_background);
            let mut connected = None;
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                if let Ok(c) = open_pipe_with_busy_retry(pipe_path).await {
                    connected = Some(c);
                    break;
                }
            }
            connected.ok_or_else(|| {
                FluxaError::Io("Could not connect to Fluxa core named pipe".into())
            })?
        }
        Err(e) => {
            return Err(FluxaError::Io(format!(
                "Could not connect to Fluxa core named pipe: {e}"
            )));
        }
    };

    let mut line = serde_json::to_string(msg).map_err(|e| FluxaError::Protocol(e.to_string()))?;
    line.push('\n');
    pipe.write_all(line.as_bytes()).await?;
    pipe.flush().await?;

    let mut reader = BufReader::new(pipe);
    let mut resp_line = String::new();
    reader.read_line(&mut resp_line).await?;
    let reply: HostToExtensionMessage = serde_json::from_str(resp_line.trim())
        .map_err(|e| FluxaError::Protocol(format!("Invalid reply from core pipe: {e}")))?;
    Ok(reply)
}

fn try_spawn_core(background: bool) {
    if let Ok(cur_exe) = std::env::current_exe() {
        if let Some(dir) = cur_exe.parent() {
            // Avoid spawning stale binary if running inside test target directory `deps`
            if dir.file_name().and_then(|s| s.to_str()) == Some("deps") {
                return;
            }
            let core_exe = dir.join("fluxa.exe");
            if core_exe.exists() {
                let mut cmd = std::process::Command::new(core_exe);
                if background {
                    cmd.arg("--background");
                }
                let _ = cmd.spawn();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn native_messaging_frame_roundtrip_and_security_validation() {
        let req = ExtensionToHostMessage::Handshake {
            extension_version: "1.0.0".into(),
        };
        let json = serde_json::to_vec(&req).unwrap();
        let mut wire = Vec::new();
        wire.extend_from_slice(&(json.len() as u32).to_le_bytes());
        wire.extend_from_slice(&json);

        let mut cursor = Cursor::new(wire);
        let decoded = read_native_frame(&mut cursor).unwrap().unwrap();
        assert_eq!(decoded, req);

        // Reject javascript: or file: URLs
        let bad = ExtensionToHostMessage::CaptureDownload {
            url: "file:///C:/Windows/System32/cmd.exe".into(),
            file_name: None,
            referer: None,
            user_agent: None,
            cookies: None,
            headers: Default::default(),
            size: None,
            content_type: None,
            page_url: None,
            open_dialog: false,
            queue_id: None,
            media_type: None,
            auto_start: None,
        };
        assert!(validate_extension_message(&bad).is_err());
    }

    #[test]
    fn native_host_manifest_writes_valid_utf8_without_bom_for_non_ascii_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let non_ascii_dir = tmp.path().join("Jörg_日本語_Загрузки_Fluxa");
        std::fs::create_dir_all(&non_ascii_dir).unwrap();
        // Place portable.flag so resolve_manifest_path_for_host_exe resolves inside non_ascii_dir/data
        std::fs::write(
            non_ascii_dir.join(fluxa_common::brand::PORTABLE_FLAG_FILE),
            b"",
        )
        .unwrap();

        let host_exe = non_ascii_dir.join("fluxa-host.exe");
        std::fs::write(&host_exe, b"stub").unwrap();

        let manifest_path = resolve_manifest_path_for_host_exe(&host_exe);
        assert_eq!(
            manifest_path,
            non_ascii_dir
                .join("data")
                .join("native-messaging")
                .join("com.fluxa.host.json")
        );

        write_native_host_manifest_for_exe(&host_exe, &manifest_path).unwrap();

        let raw_bytes = std::fs::read(&manifest_path).unwrap();
        assert!(
            !raw_bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
            "manifest JSON must never start with a UTF-8 BOM"
        );
        let utf8_text =
            std::str::from_utf8(&raw_bytes).expect("manifest must be valid UTF-8, never ANSI/CP1252");
        let parsed: fluxa_core::FirefoxNativeHostManifest =
            serde_json::from_str(utf8_text).expect("valid Firefox native host JSON");

        assert_eq!(parsed.name, "com.fluxa.host");
        assert_eq!(parsed.kind, "stdio");
        assert_eq!(parsed.allowed_extensions, vec!["fluxa-extension@fluxa.app"]);
        assert!(
            parsed.path.contains("Jörg_日本語_Загрузки_Fluxa"),
            "non-ASCII directory characters must survive roundtrip intact: {}",
            parsed.path
        );
        assert!(
            !parsed.path.starts_with(r"\\?\"),
            "manifest path must not start with verbatim \\\\?\\ prefix: {}",
            parsed.path
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn pipe_client_retries_error_pipe_busy_without_failing() {
        use tokio::net::windows::named_pipe::ServerOptions;

        let pipe_name = format!(r"\\.\pipe\fluxa-host-busy-{}", uuid::Uuid::new_v4());
        // Create single instance (max_instances(1)) and occupy it immediately so a second open
        // gets ERROR_PIPE_BUSY (231) until a new server instance is created 80ms later.
        let server1 = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&pipe_name)
            .unwrap();
        let _busy_client = ClientOptions::new().open(&pipe_name).unwrap();
        server1.connect().await.unwrap();

        let pipe_for_srv2 = pipe_name.clone();
        let srv_task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let server2 = ServerOptions::new().create(&pipe_for_srv2).unwrap();
            server2.connect().await.unwrap();
            let mut reader = BufReader::new(server2);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let ack = HostToExtensionMessage::HandshakeAck {
                ok: true,
                app_name: APP_NAME.to_string(),
                host_version: APP_VERSION.to_string(),
                core_running: true,
            };
            let mut resp = serde_json::to_string(&ack).unwrap();
            resp.push('\n');
            reader.get_mut().write_all(resp.as_bytes()).await.unwrap();
            reader.get_mut().flush().await.unwrap();
        });

        let reply = forward_to_core_over_pipe_path(
            &ExtensionToHostMessage::Handshake {
                extension_version: "1.0.0".into(),
            },
            &pipe_name,
        )
        .await
        .unwrap();

        srv_task.await.unwrap();
        assert_eq!(
            reply,
            HostToExtensionMessage::HandshakeAck {
                ok: true,
                app_name: APP_NAME.to_string(),
                host_version: APP_VERSION.to_string(),
                core_running: true,
            }
        );
    }

    #[tokio::test]
    async fn passive_sniffed_media_does_not_spawn_core_when_pipe_offline() {
        let missing_pipe = format!(r"\\.\pipe\fluxa-offline-{}", uuid::Uuid::new_v4());
        let msg = ExtensionToHostMessage::SniffedMedia(fluxa_common::SniffedMediaItem {
            id: "sniff-1".into(),
            tab_id: 7,
            tab_url: "https://example.com/watch".into(),
            tab_title: "Example".into(),
            media_url: "https://cdn.example.com/video.m3u8".into(),
            content_type: "application/vnd.apple.mpegurl".into(),
            size: None,
            kind: fluxa_common::DownloadKind::Hls,
            detected_at: 1_735_689_600,
            headers: Default::default(),
        });

        let start = std::time::Instant::now();
        let reply = forward_to_core_over_pipe_path(&msg, &missing_pipe)
            .await
            .unwrap();
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "passive SniffedMedia must return immediately without spawning/polling core"
        );
        assert_eq!(
            reply,
            HostToExtensionMessage::DownloadAccepted {
                ok: true,
                download_id: "ignored_core_offline".into(),
            }
        );
    }
}
