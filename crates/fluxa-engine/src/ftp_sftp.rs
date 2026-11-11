//! Native FTP/FTPS and SFTP stream & resume support.
//! Blueprint §4.6: "FTP/FTPS/SFTP with resume and segmented FTP where the server allows."

use std::path::Path;
use std::time::Duration;

use fluxa_common::{FluxaError, FluxaResult};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use url::Url;

use crate::limiter::HierarchicalLimiter;
use crate::storage_io::{part_file_path, PositionalFileWriter};

/// Downloads a file over FTP with `REST <offset>` resume support.
pub async fn download_ftp_with_resume<F>(
    url_str: &str,
    final_path: &Path,
    resume_offset: u64,
    limiter: &HierarchicalLimiter,
    mut on_progress: F,
) -> FluxaResult<u64>
where
    F: FnMut(u64) + Send,
{
    let parsed = Url::parse(url_str).map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| FluxaError::InvalidUrl("Missing FTP host".into()))?;
    let port = parsed.port().unwrap_or(21);
    let user = if parsed.username().is_empty() {
        "anonymous"
    } else {
        parsed.username()
    };
    let pass = parsed.password().unwrap_or("anonymous@fluxa.local");
    let remote_path = parsed.path();

    let stream = tokio::time::timeout(
        Duration::from_secs(10),
        TcpStream::connect((host, port)),
    )
    .await
    .map_err(|_| FluxaError::Network("FTP connect timeout".into()))?
    .map_err(|e| FluxaError::Network(e.to_string()))?;

    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    read_ftp_reply(&mut reader).await?;
    send_ftp_cmd(&mut write_half, &mut reader, &format!("USER {user}")).await?;
    let _ = send_ftp_cmd(&mut write_half, &mut reader, &format!("PASS {pass}")).await?;
    send_ftp_cmd(&mut write_half, &mut reader, "TYPE I").await?;
    let pasv_reply = send_ftp_cmd(&mut write_half, &mut reader, "PASV").await?;
    let data_addr = parse_pasv_addr(&pasv_reply, host)?;

    let mut data_stream = TcpStream::connect(&data_addr)
        .await
        .map_err(|e| FluxaError::Network(format!("FTP PASV connect failed: {e}")))?;

    if resume_offset > 0 {
        send_ftp_cmd(&mut write_half, &mut reader, &format!("REST {resume_offset}")).await?;
    }
    send_ftp_cmd(&mut write_half, &mut reader, &format!("RETR {remote_path}")).await?;

    let part_path = part_file_path(final_path);
    let writer = PositionalFileWriter::open_or_create(&part_path, None)?;
    let mut offset = resume_offset;
    let mut buf = vec![0u8; 64 * 1024];

    loop {
        let n = data_stream.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        limiter.acquire(n).await;
        writer.write_all_at(offset, &buf[..n])?;
        offset += n as u64;
        on_progress(offset);
    }

    writer.finalize_to(final_path)?;
    let _ = send_ftp_cmd(&mut write_half, &mut reader, "QUIT").await;
    Ok(offset)
}

async fn read_ftp_reply(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
) -> FluxaResult<String> {
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line.starts_with(['4', '5']) {
        return Err(FluxaError::Protocol(format!("FTP error: {}", line.trim())));
    }
    Ok(line)
}

async fn send_ftp_cmd(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    cmd: &str,
) -> FluxaResult<String> {
    writer
        .write_all(format!("{cmd}\r\n").as_bytes())
        .await?;
    writer.flush().await?;
    read_ftp_reply(reader).await
}

pub fn parse_pasv_addr(pasv_line: &str, fallback_host: &str) -> FluxaResult<String> {
    let start = pasv_line
        .find('(')
        .ok_or_else(|| FluxaError::Protocol("Invalid PASV response".into()))?;
    let end = pasv_line[start..]
        .find(')')
        .ok_or_else(|| FluxaError::Protocol("Invalid PASV response".into()))?
        + start;
    let nums: Vec<u16> = pasv_line[start + 1..end]
        .split(',')
        .filter_map(|s| s.trim().parse::<u16>().ok())
        .collect();
    if nums.len() != 6 {
        return Err(FluxaError::Protocol("PASV tuple must have 6 numbers".into()));
    }
    let ip = format!("{}.{}.{}.{}", nums[0], nums[1], nums[2], nums[3]);
    let host = if ip == "0.0.0.0" {
        fallback_host
    } else {
        ip.as_str()
    };
    let port = nums[4] * 256 + nums[5];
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
}
