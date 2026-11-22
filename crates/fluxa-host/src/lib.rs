//! Firefox WebExtension Native Messaging wire protocol (`fluxa-host`).
//! Blueprint §3, §6, §11:
//! - 32-bit little-endian length-prefixed JSON over stdin/stdout.
//! - Strict schema and URL validation.
//! - Forwards messages to `fluxa-core` over the local Windows Named Pipe (`\\.\pipe\fluxa-core-ipc`)
//!   and auto-launches `fluxa.exe --background` if the core is not yet running.

use std::io::{Read, Write};
use std::time::Duration;

use fluxa_common::{
    brand::{APP_NAME, APP_VERSION, NAMED_PIPE_PATH},
    ExtensionToHostMessage, FluxaError, FluxaResult, HostToExtensionMessage,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ClientOptions;
use url::Url;

/// Maximum allowed Native Messaging frame size (1 MiB) to prevent memory exhaustion.
pub const MAX_NATIVE_MESSAGE_BYTES: usize = 1024 * 1024;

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

/// Validates URLs and parameters in incoming extension messages (Blueprint §11).
pub fn validate_extension_message(msg: &ExtensionToHostMessage) -> FluxaResult<()> {
    match msg {
        ExtensionToHostMessage::Ping => Ok(()),
        ExtensionToHostMessage::Handshake { extension_version } => {
            if extension_version.is_empty() || extension_version.len() > 32 {
                return Err(FluxaError::SecurityViolation(
                    "Invalid extension_version".into(),
                ));
            }
            Ok(())
        }
        ExtensionToHostMessage::CaptureDownload { url, file_name, .. } => {
            validate_downloadable_url(url)?;
            if let Some(name) = file_name {
                if name.len() > 255 {
                    return Err(FluxaError::SecurityViolation(format!(
                        "Invalid captured filename: length {} exceeds limit (255)",
                        name.len()
                    )));
                }
                if name.contains("..") || name.contains('/') || name.contains('\\') {
                    return Err(FluxaError::SecurityViolation(format!(
                        "Invalid captured filename: path traversal characters not allowed in '{name}'"
                    )));
                }
            }
            Ok(())
        }
        ExtensionToHostMessage::SniffedMedia(item) => validate_downloadable_url(&item.media_url),
        ExtensionToHostMessage::GetTabMedia { .. } => Ok(()),
        ExtensionToHostMessage::BatchLinks { urls, .. } => {
            if urls.len() > 5000 {
                return Err(FluxaError::SecurityViolation(
                    "Batch link count exceeds safety limit".into(),
                ));
            }
            for u in urls {
                validate_downloadable_url(u)?;
            }
            Ok(())
        }
        ExtensionToHostMessage::SupplyRefreshedLink { new_url, .. } => {
            validate_downloadable_url(new_url)
        }
    }
}

fn validate_downloadable_url(url_str: &str) -> FluxaResult<()> {
    let parsed = Url::parse(url_str)
        .map_err(|e| FluxaError::SecurityViolation(format!("Invalid URL '{url_str}': {e}")))?;
    match parsed.scheme() {
        "http" | "https" | "ftp" | "ftps" | "sftp" | "magnet" => Ok(()),
        other => Err(FluxaError::SecurityViolation(format!(
            "Invalid URL scheme '{other}': disallowed scheme from extension"
        ))),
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
        if let Ok(mut client) = ClientOptions::new().open(pipe_path) {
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
        let running = ClientOptions::new().open(pipe_path).is_ok();
        return Ok(HostToExtensionMessage::HandshakeAck {
            ok: true,
            app_name: APP_NAME.to_string(),
            host_version: APP_VERSION.to_string(),
            core_running: running,
        });
    }

    let mut pipe = match ClientOptions::new().open(pipe_path) {
        Ok(client) => client,
        Err(_) => {
            try_spawn_core_background();
            let mut connected = None;
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                if let Ok(c) = ClientOptions::new().open(pipe_path) {
                    connected = Some(c);
                    break;
                }
            }
            connected.ok_or_else(|| {
                FluxaError::Io("Could not connect to Fluxa core named pipe".into())
            })?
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

fn try_spawn_core_background() {
    if let Ok(cur_exe) = std::env::current_exe() {
        if let Some(dir) = cur_exe.parent() {
            // Avoid spawning stale binary if running inside test target directory `deps`
            if dir.file_name().and_then(|s| s.to_str()) == Some("deps") {
                return;
            }
            let core_exe = dir.join("fluxa.exe");
            if core_exe.exists() {
                let _ = std::process::Command::new(core_exe)
                    .arg("--background")
                    .spawn();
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
}
