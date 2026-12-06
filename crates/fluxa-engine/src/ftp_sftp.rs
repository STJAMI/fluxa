//! Native FTP/FTPS and SFTP stream & resume support.
//! Blueprint §4.6: "FTP/FTPS/SFTP with resume and segmented FTP where the server allows."

use std::path::Path;
use std::time::Duration;

use fluxa_common::{FluxaError, FluxaResult};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use url::Url;

use crate::downloader::JobControlHandle;
use crate::limiter::HierarchicalLimiter;
use crate::storage_io::{part_file_path, PositionalFileWriter};

/// Redacts sensitive passwords in HTTP/HTTPS/FTP/FTPS/SFTP URLs for logging, backups, and display.
pub fn redact_ftp_credentials(url_str: &str) -> String {
    if let Ok(mut parsed) = Url::parse(url_str) {
        if parsed.password().is_some() {
            let _ = parsed.set_password(Some("***"));
            return parsed.to_string();
        }
    }
    url_str.to_string()
}

/// Downloads a file over FTP with `SIZE` query, `REST <offset>` resume support,
/// and live cancellation/pause checking.
pub async fn download_ftp_with_resume<F>(
    url_str: &str,
    final_path: &Path,
    resume_offset: u64,
    limiter: &HierarchicalLimiter,
    ctrl: Option<&JobControlHandle>,
    temp_part_path: Option<&Path>,
    mut on_progress: F,
) -> FluxaResult<u64>
where
    F: FnMut(u64, Option<u64>) + Send,
{
    let parsed = Url::parse(url_str).map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;

    // Honest SFTP / FTPS checks: never route sftp:// or ftps:// into plaintext FTP TCP commands
    if parsed.scheme() == "sftp" {
        return Err(FluxaError::Protocol(
            "SFTP protocol not supported; please use FTP or HTTP".into(),
        ));
    }
    if parsed.scheme() == "ftps" {
        return Err(FluxaError::Protocol(
            "FTPS (FTP over TLS) is not supported yet; refusing plaintext FTP fallback".into(),
        ));
    }
    if parsed.scheme() != "ftp" {
        return Err(FluxaError::InvalidUrl(format!(
            "Unsupported scheme: {}",
            parsed.scheme()
        )));
    }

    let host = parsed
        .host_str()
        .ok_or_else(|| FluxaError::InvalidUrl("Missing FTP host".into()))?;
    let port = parsed.port().unwrap_or(21);
    let raw_user = if parsed.username().is_empty() {
        "anonymous"
    } else {
        parsed.username()
    };
    let raw_pass = parsed.password().unwrap_or("anonymous@fluxa.local");
    let raw_remote_path = parsed.path();

    let user = percent_encoding::percent_decode_str(raw_user).decode_utf8_lossy();
    let pass = percent_encoding::percent_decode_str(raw_pass).decode_utf8_lossy();
    let remote_path = percent_encoding::percent_decode_str(raw_remote_path).decode_utf8_lossy();

    // Prevent FTP CRLF command injection in credentials or path (raw or percent-encoded)
    for (field, val) in [
        ("username", raw_user),
        ("username", user.as_ref()),
        ("password", raw_pass),
        ("password", pass.as_ref()),
        ("path", raw_remote_path),
        ("path", remote_path.as_ref()),
    ] {
        let lower = val.to_ascii_lowercase();
        if val.contains('\r')
            || val.contains('\n')
            || val.contains('\0')
            || lower.contains("%0d")
            || lower.contains("%0a")
            || lower.contains("%00")
        {
            return Err(FluxaError::SecurityViolation(format!(
                "Invalid control characters in FTP {field}"
            )));
        }
    }

    let stream = tokio::select! {
        res = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect((host, port))) => {
            res.map_err(|_| FluxaError::Network("FTP connect timeout".into()))?
                .map_err(|e| FluxaError::Network(e.to_string()))?
        }
        _ = wait_optional_stop(ctrl) => {
            return Err(FluxaError::Cancelled);
        }
    };

    let ctrl_peer_ip = stream
        .peer_addr()
        .map_err(|e| FluxaError::Network(format!("Failed to resolve FTP peer address: {e}")))?
        .ip();

    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    // Initial server greeting (can be multi-line RFC 959 banner)
    read_ftp_response_cancellable(&mut reader, ctrl).await?;
    let (user_code, _) = send_ftp_cmd_cancellable(&mut write_half, &mut reader, &format!("USER {user}"), ctrl).await?;
    if user_code == 331 {
        send_ftp_cmd_cancellable(&mut write_half, &mut reader, &format!("PASS {pass}"), ctrl).await?;
    }
    send_ftp_cmd_cancellable(&mut write_half, &mut reader, "TYPE I", ctrl).await?;

    // Query remote file size via SIZE command
    let size_reply = send_ftp_cmd_cancellable(&mut write_half, &mut reader, &format!("SIZE {remote_path}"), ctrl).await;
    let remote_size = match size_reply {
        Ok((213, ref reply)) => {
            reply
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse::<u64>().ok())
        }
        _ => None,
    };

    let (_pasv_code, pasv_reply) = send_ftp_cmd_cancellable(&mut write_half, &mut reader, "PASV", ctrl).await?;
    // Ignore arbitrary server-supplied IPv4 addresses (prevent FTP PASV bounce / SSRF):
    // always pin the data connection to the control socket's peer IP + parsed PASV port.
    let pasv_addr = parse_pasv_addr(&pasv_reply, host)?;
    let pasv_port: u16 = pasv_addr
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .ok_or_else(|| FluxaError::Protocol("Failed to parse PASV port".into()))?;

    let mut data_stream = tokio::select! {
        res = tokio::time::timeout(Duration::from_secs(30), TcpStream::connect((ctrl_peer_ip, pasv_port))) => {
            res.map_err(|_| FluxaError::Network("FTP PASV data connect timeout".into()))?
                .map_err(|e| FluxaError::Network(format!("FTP PASV connect failed: {e}")))?
        }
        _ = wait_optional_stop(ctrl) => {
            return Err(FluxaError::Cancelled);
        }
    };

    let part_path = if let Some(t) = temp_part_path {
        if t.exists() {
            t.to_path_buf()
        } else if part_file_path(final_path).exists() {
            part_file_path(final_path)
        } else {
            t.to_path_buf()
        }
    } else {
        part_file_path(final_path)
    };

    // Validate resume offset against actual on-disk part length so we never leave a zero hole
    let actual_part_len = std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    let effective_resume = if resume_offset > 0 && actual_part_len >= resume_offset {
        resume_offset
    } else {
        0
    };

    if effective_resume > 0 {
        let (rest_code, rest_reply) = send_ftp_cmd_cancellable(&mut write_half, &mut reader, &format!("REST {effective_resume}"), ctrl).await?;
        if (400..=599).contains(&rest_code) {
            return Err(FluxaError::Protocol(format!("FTP REST failed: {}", rest_reply.trim())));
        }
    }
    send_ftp_cmd_cancellable(&mut write_half, &mut reader, &format!("RETR {remote_path}"), ctrl).await?;

    let writer = PositionalFileWriter::open_or_create(&part_path, remote_size)?;
    let mut offset = effective_resume;
    let mut buf = vec![0u8; 64 * 1024];

    loop {
        if let Some(c) = ctrl {
            if c.is_paused() || c.is_cancelled() {
                writer.sync_all()?;
                drop(writer);
                return Err(FluxaError::Cancelled);
            }
        }

        let n = tokio::select! {
            read_res = tokio::time::timeout(Duration::from_secs(30), data_stream.read(&mut buf)) => {
                read_res
                    .map_err(|_| FluxaError::Network("FTP data read timeout".into()))?
                    .map_err(|e| FluxaError::Network(format!("FTP data read error: {e}")))?
            }
            _ = wait_optional_stop(ctrl) => {
                writer.sync_all()?;
                drop(writer);
                return Err(FluxaError::Cancelled);
            }
        };

        if n == 0 {
            break;
        }
        tokio::select! {
            _ = limiter.acquire(n) => {}
            _ = wait_optional_stop(ctrl) => {
                writer.sync_all()?;
                drop(writer);
                return Err(FluxaError::Cancelled);
            }
        }
        writer.write_all_at(offset, &buf[..n])?;
        offset += n as u64;
        on_progress(offset, remote_size);
    }

    drop(data_stream);

    // Verify transfer completeness BEFORE finalizing so premature data-socket EOF never corrupts final_path
    if let Some(expected) = remote_size {
        if offset < expected {
            writer.sync_all()?;
            drop(writer);
            return Err(FluxaError::Network(format!(
                "FTP transfer truncated: received {offset} of {expected} bytes"
            )));
        }
    }

    // Verify FTP control channel reports completion (226 / 250) when readable
    match read_ftp_response_cancellable(&mut reader, ctrl).await {
        Ok((code, reply)) if code == 226 || code == 250 || (200..=299).contains(&code) => {
            let _ = reply;
        }
        Ok((code, reply)) => {
            writer.sync_all()?;
            drop(writer);
            return Err(FluxaError::Protocol(format!(
                "FTP transfer did not complete cleanly (code {code}): {}",
                reply.trim()
            )));
        }
        Err(e) => {
            // If remote_size was known and exact bytes arrived, tolerate servers closing control early;
            // otherwise surface the transfer error.
            if remote_size != Some(offset) {
                writer.sync_all()?;
                drop(writer);
                return Err(e);
            }
        }
    }

    writer.set_len(offset)?;
    writer.finalize_to(final_path)?;
    let _ = send_ftp_cmd_cancellable(&mut write_half, &mut reader, "QUIT", ctrl).await;
    Ok(offset)
}

async fn wait_optional_stop(ctrl: Option<&JobControlHandle>) {
    if let Some(c) = ctrl {
        c.wait_for_stop().await;
    } else {
        futures_util::future::pending::<()>().await;
    }
}

async fn read_ftp_response_cancellable<R>(
    reader: &mut R,
    ctrl: Option<&JobControlHandle>,
) -> FluxaResult<(u16, String)>
where
    R: AsyncBufReadExt + Unpin,
{
    tokio::select! {
        res = tokio::time::timeout(Duration::from_secs(30), read_ftp_response(reader)) => {
            res.map_err(|_| FluxaError::Network("FTP control response timeout".into()))?
        }
        _ = wait_optional_stop(ctrl) => Err(FluxaError::Cancelled),
    }
}

async fn send_ftp_cmd_cancellable(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    cmd: &str,
    ctrl: Option<&JobControlHandle>,
) -> FluxaResult<(u16, String)> {
    tokio::select! {
        res = tokio::time::timeout(Duration::from_secs(30), send_ftp_cmd(writer, reader, cmd)) => {
            res.map_err(|_| FluxaError::Network("FTP control command timeout".into()))?
        }
        _ = wait_optional_stop(ctrl) => Err(FluxaError::Cancelled),
    }
}

/// Reads a complete FTP response according to RFC 959, including multi-line responses.
///
/// Multi-line responses start with `xyz-text\r\n` and end with `xyz text\r\n`
/// (same 3-digit code followed by space or end-of-line).
pub async fn read_ftp_response<R>(reader: &mut R) -> FluxaResult<(u16, String)>
where
    R: AsyncBufReadExt + Unpin,
{
    let mut line = String::new();
    let n = reader.read_line(&mut line).await?;
    if n == 0 {
        return Err(FluxaError::Network(
            "FTP connection closed by remote host".into(),
        ));
    }

    let trimmed = line.trim_end_matches(['\r', '\n']);
    let code_bytes = trimmed
        .as_bytes()
        .get(..3)
        .ok_or_else(|| FluxaError::Protocol(format!("Malformed FTP response: {line:?}")))?;
    let code_digits = std::str::from_utf8(code_bytes)
        .map_err(|_| FluxaError::Protocol(format!("Invalid FTP status code: {line:?}")))?;
    let code: u16 = code_digits
        .parse()
        .map_err(|_| FluxaError::Protocol(format!("Invalid FTP status code: {line:?}")))?;

    let mut full_text = line.clone();

    // Check if this is the start of an RFC 959 multi-line response (e.g. "220-...")
    if trimmed.as_bytes().get(3) == Some(&b'-') {
        loop {
            let mut next_line = String::new();
            let bytes_read = reader.read_line(&mut next_line).await?;
            if bytes_read == 0 {
                return Err(FluxaError::Network(
                    "FTP connection closed during multiline response".into(),
                ));
            }
            full_text.push_str(&next_line);
            let next_trimmed = next_line.trim_end_matches(['\r', '\n']);
            // The multiline response terminates ONLY when a line begins with the same 3-digit code
            // followed by a space ' ' (or end of line). Use byte slicing so multi-byte UTF-8 never panics.
            let next_bytes = next_trimmed.as_bytes();
            if next_bytes.get(..3) == Some(code_bytes)
                && (next_bytes.len() == 3 || next_bytes.get(3) == Some(&b' '))
            {
                break;
            }
        }
    }

    if (400..=599).contains(&code) {
        return Err(FluxaError::Protocol(format!(
            "FTP error {code}: {}",
            full_text.trim()
        )));
    }

    Ok((code, full_text))
}

async fn send_ftp_cmd(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    cmd: &str,
) -> FluxaResult<(u16, String)> {
    if cmd.contains('\r') || cmd.contains('\n') || cmd.contains('\0') {
        return Err(FluxaError::SecurityViolation(
            "FTP control command contains forbidden control characters".into(),
        ));
    }
    writer
        .write_all(format!("{cmd}\r\n").as_bytes())
        .await?;
    writer.flush().await?;
    read_ftp_response(reader).await
}

pub fn parse_pasv_addr(pasv_line: &str, fallback_host: &str) -> FluxaResult<String> {
    let candidate = if let (Some(start), Some(end)) = (pasv_line.find('('), pasv_line.rfind(')')) {
        if start < end {
            &pasv_line[start + 1..end]
        } else {
            pasv_line
        }
    } else {
        pasv_line
    };

    let mut parts: Vec<u16> = Vec::new();
    for token in candidate.split([',', ' ', '(', ')', '.']) {
        let t = token.trim();
        if let Ok(n) = t.parse::<u16>() {
            parts.push(n);
        } else if !parts.is_empty() && parts.len() < 6 {
            parts.clear();
        } else if parts.len() == 6 {
            break;
        }
    }

    if parts.len() < 6 {
        let comma_nums: Vec<u16> = candidate
            .split(',')
            .filter_map(|s| {
                let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
                digits.parse::<u16>().ok()
            })
            .collect();
        if comma_nums.len() == 6 {
            parts = comma_nums;
        }
    }

    if parts.len() != 6 || parts.iter().any(|&p| p > 255) {
        return Err(FluxaError::Protocol("Invalid PASV response".into()));
    }

    let ip = format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3]);
    let host = if ip == "0.0.0.0" {
        fallback_host
    } else {
        ip.as_str()
    };
    let port = parts[4].saturating_mul(256).saturating_add(parts[5]);
    Ok(format!("{host}:{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasv_parser_extracts_ip_and_port() {
        let addr =
            parse_pasv_addr("227 Entering Passive Mode (127,0,0,1,195,149).", "localhost").unwrap();
        assert_eq!(addr, "127.0.0.1:50069");
    }

    #[tokio::test]
    async fn test_sftp_returns_unsupported_error_and_credentials_are_redacted() {
        // Redaction verification
        let redacted = redact_ftp_credentials("ftp://admin:supersecret@127.0.0.1:2121/files/data.bin");
        assert_eq!(redacted, "ftp://admin:***@127.0.0.1:2121/files/data.bin");

        // Non-credential URL remains unchanged
        let plain = redact_ftp_credentials("ftp://127.0.0.1:2121/pub/test.iso");
        assert_eq!(plain, "ftp://127.0.0.1:2121/pub/test.iso");

        // SFTP honesty check: MUST reject sftp:// with clear protocol error instead of routing to FTP
        let limiter = HierarchicalLimiter::new(
            crate::limiter::TokenBucketLimiter::new(None),
            None,
        );
        let temp_dir = tempfile::tempdir().unwrap();
        let target = temp_dir.path().join("test.bin");
        let res = download_ftp_with_resume(
            "sftp://example.com/secure.bin",
            &target,
            0,
            &limiter,
            None,
            None,
            |_bytes, _size| {},
        )
        .await;

        match res {
            Err(FluxaError::Protocol(msg)) => {
                assert!(
                    msg.contains("SFTP protocol not supported"),
                    "Expected SFTP error, got: {msg}"
                );
            }
            other => panic!("Expected SFTP Protocol error, got: {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_mock_ftp_download_with_size_and_rest_resume() {
        let test_data = (0..8192).map(|i| (i % 251) as u8).collect::<Vec<u8>>();
        let ftp_server = fluxa_testserver::MockFtpServer::spawn(test_data.clone()).await;

        let limiter = HierarchicalLimiter::new(
            crate::limiter::TokenBucketLimiter::new(None),
            None,
        );
        let temp_dir = tempfile::tempdir().unwrap();
        let target = temp_dir.path().join("downloaded.bin");

        let mut observed_size = None;
        let downloaded = download_ftp_with_resume(
            &ftp_server.url("/pub/sample.bin"),
            &target,
            0,
            &limiter,
            None,
            None,
            |_bytes, size_opt| {
                if size_opt.is_some() {
                    observed_size = size_opt;
                }
            },
        )
        .await
        .unwrap();

        assert_eq!(downloaded, 8192);
        assert_eq!(observed_size, Some(8192));
        let read_bytes = std::fs::read(&target).unwrap();
        assert_eq!(read_bytes, test_data);

        // Test resume with REST offset
        let target_resume = temp_dir.path().join("resumed.bin");
        let part_file = part_file_path(&target_resume);
        // Pre-fill first 4096 bytes into part file
        std::fs::write(&part_file, &test_data[..4096]).unwrap();

        let resumed = download_ftp_with_resume(
            &ftp_server.url("/pub/sample.bin"),
            &target_resume,
            4096,
            &limiter,
            None,
            None,
            |_bytes, _size| {},
        )
        .await
        .unwrap();

        assert_eq!(resumed, 8192);
        let resumed_bytes = std::fs::read(&target_resume).unwrap();
        assert_eq!(resumed_bytes, test_data);
    }

    #[tokio::test]
    async fn test_multiline_ftp_banner_downloads_cleanly() {
        let test_data = (0..4096).map(|i| (i % 251) as u8).collect::<Vec<u8>>();
        let ftp_server = fluxa_testserver::MockFtpServer::spawn_with_multiline_banners(test_data.clone()).await;

        let limiter = HierarchicalLimiter::new(
            crate::limiter::TokenBucketLimiter::new(None),
            None,
        );
        let temp_dir = tempfile::tempdir().unwrap();
        let target = temp_dir.path().join("multiline.bin");

        let downloaded = download_ftp_with_resume(
            &ftp_server.url("/pub/multiline.bin"),
            &target,
            0,
            &limiter,
            None,
            None,
            |_bytes, _size| {},
        )
        .await
        .unwrap();

        assert_eq!(downloaded, 4096);
        let on_disk = std::fs::read(&target).unwrap();
        assert_eq!(on_disk, test_data);
    }

    #[tokio::test]
    async fn test_ftps_returns_unsupported_error_and_ftp_rejects_crlf_injection() {
        let limiter = HierarchicalLimiter::new(
            crate::limiter::TokenBucketLimiter::new(None),
            None,
        );
        let temp_dir = tempfile::tempdir().unwrap();
        let target = temp_dir.path().join("ftps_out.bin");

        // 1. ftps:// must return an explicit unsupported error (never downgrade to plaintext TCP)
        let ftps_err = download_ftp_with_resume(
            "ftps://user:secret@127.0.0.1:21/file.bin",
            &target,
            0,
            &limiter,
            None,
            None,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(
            matches!(ftps_err, FluxaError::Protocol(ref m) if m.to_lowercase().contains("ftps")),
            "expected explicit FTPS unsupported error, got: {ftps_err:?}"
        );

        // 2. CRLF injection in FTP username/path must be rejected as SecurityViolation
        let crlf_path_err = download_ftp_with_resume(
            "ftp://127.0.0.1:21/pub/file%0d%0aDELE%20secret.txt",
            &target,
            0,
            &limiter,
            None,
            None,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(
            matches!(crlf_path_err, FluxaError::SecurityViolation(_)),
            "expected SecurityViolation for CRLF in FTP path, got: {crlf_path_err:?}"
        );

        let crlf_user_err = download_ftp_with_resume(
            "ftp://admin%0d%0aPASS%20x:pw@127.0.0.1:21/file.bin",
            &target,
            0,
            &limiter,
            None,
            None,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(
            matches!(crlf_user_err, FluxaError::SecurityViolation(_)),
            "expected SecurityViolation for CRLF in FTP username, got: {crlf_user_err:?}"
        );
    }
}
