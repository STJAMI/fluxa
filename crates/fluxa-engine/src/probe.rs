//! URL probing and RFC 6266 filename extraction.
//! Blueprint §4.1:
//! - Send HEAD; if refused, send GET with Range: bytes=0-0.
//! - Read: final URL after redirects, Content-Length, Accept-Ranges,
//!   Content-Disposition (RFC 6266 filename), Content-Type, ETag, Last-Modified.
//! - Decide mode: segmented (ranges supported and size known), single stream (no ranges),
//!   or unknown size (chunked).

use std::collections::BTreeMap;
use std::time::Duration;

use fluxa_common::{DownloadKind, FluxaError, FluxaResult, ProbeResult, ProxyConfig, StreamMode};
use percent_encoding::percent_decode_str;
use url::Url;

use crate::downloader::{build_http_client, HttpClientOptions};
use crate::storage_io::sanitize_windows_filename;

/// Splits a header value on `;` while respecting quoted strings (`"..."`).
fn split_header_params(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut escaped = false;
    let mut start = 0usize;
    for (idx, ch) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => {
                parts.push(&input[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&input[start..]);
    parts
}

/// Parses RFC 6266 `Content-Disposition` header, preferring `filename*=UTF-8''...` over `filename="..."`.
pub fn parse_content_disposition_filename(header_value: &str) -> Option<String> {
    let mut fallback: Option<String> = None;

    for raw_part in split_header_params(header_value).into_iter().skip(1) {
        let part = raw_part.trim();
        let Some((raw_key, raw_val)) = part.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        let val = raw_val.trim();

        if key.eq_ignore_ascii_case("filename*") {
            let ext_val = val.trim_matches('"');
            let encoded = if let Some((_, after_quotes)) = ext_val.split_once("''") {
                after_quotes
            } else {
                ext_val
            };
            let decoded = percent_decode_str(encoded).decode_utf8_lossy();
            let cleaned = sanitize_windows_filename(decoded.trim());
            if !cleaned.is_empty() {
                return Some(cleaned);
            }
        } else if key.eq_ignore_ascii_case("filename") {
            let unquoted = val
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .unwrap_or(val)
                .replace("\\\"", "\"");
            // RFC 6266: plain `filename=` is NOT percent-encoded (only `filename*=` is).
            let cleaned = sanitize_windows_filename(unquoted.trim());
            if !cleaned.is_empty() {
                fallback = Some(cleaned);
            }
        }
    }

    fallback
}

/// Derives a sanitized filename from a URL path if `Content-Disposition` is absent.
pub fn filename_from_url(url_str: &str) -> String {
    if let Ok(parsed) = Url::parse(url_str) {
        if let Some(mut segments) = parsed.path_segments() {
            if let Some(last) = segments.next_back() {
                if !last.is_empty() {
                    if let Ok(decoded) = percent_decode_str(last).decode_utf8() {
                        let clean = sanitize_windows_filename(&decoded);
                        if !clean.is_empty() && clean != "." {
                            return clean;
                        }
                    }
                }
            }
        }
    }
    "download.bin".to_string()
}

/// Infers `DownloadKind` from URL scheme and path extension / content-type.
pub fn classify_download_kind(url_str: &str, content_type: Option<&str>) -> DownloadKind {
    let lower = url_str.to_ascii_lowercase();
    if lower.starts_with("magnet:") {
        return DownloadKind::Magnet;
    }
    if lower.starts_with("ftp://") {
        return DownloadKind::Ftp;
    }
    if lower.starts_with("ftps://") {
        return DownloadKind::Ftps;
    }
    if lower.starts_with("sftp://") {
        return DownloadKind::Sftp;
    }
    let path_part = lower.split('?').next().unwrap_or(&lower);
    if path_part.ends_with(".torrent") {
        return DownloadKind::Torrent;
    }
    if path_part.ends_with(".meta4") || path_part.ends_with(".metalink") {
        return DownloadKind::Metalink;
    }
    if path_part.ends_with(".m3u8")
        || content_type
            .map(|c| {
                let cl = c.to_ascii_lowercase();
                cl.contains("mpegurl") || cl.contains("x-mpegurl")
            })
            .unwrap_or(false)
    {
        return DownloadKind::Hls;
    }
    if path_part.ends_with(".mpd")
        || content_type
            .map(|c| c.to_ascii_lowercase().contains("dash+xml"))
            .unwrap_or(false)
    {
        return DownloadKind::Dash;
    }
    if lower.starts_with("https://") {
        DownloadKind::Https
    } else {
        DownloadKind::Http
    }
}

/// Parses total file size from `Content-Range: bytes 0-0/123456`.
fn parse_total_from_content_range(header_value: &str) -> Option<u64> {
    let (_, total_str) = header_value.rsplit_once('/')?;
    let total_str = total_str.trim();
    if total_str == "*" {
        None
    } else {
        total_str.parse::<u64>().ok()
    }
}

/// Probes a URL via `HEAD` and falls back to `GET` with `Range: bytes=0-0` when needed.
pub async fn probe_url(
    url_str: &str,
    headers: &BTreeMap<String, String>,
    cookies: Option<&str>,
    user_agent: Option<&str>,
    referer: Option<&str>,
    proxy: Option<&ProxyConfig>,
) -> FluxaResult<ProbeResult> {
    let parsed_url =
        Url::parse(url_str).map_err(|e| FluxaError::InvalidUrl(format!("{url_str}: {e}")))?;

    // Non-HTTP protocols return immediate metadata without an HTTP round-trip
    match parsed_url.scheme() {
        "magnet" => {
            let mut dn_opt = None;
            let mut xt_opt = None;
            for (k, v) in parsed_url.query_pairs() {
                if k == "dn" && dn_opt.is_none() && !v.trim().is_empty() {
                    let decoded = percent_decode_str(&v).decode_utf8_lossy().to_string();
                    let sanitized = sanitize_windows_filename(decoded.trim());
                    if !sanitized.is_empty() {
                        dn_opt = Some(sanitized);
                    }
                } else if k == "xt" && xt_opt.is_none() {
                    xt_opt = Some(v.to_string());
                }
            }
            let file_name = if let Some(dn) = dn_opt {
                dn
            } else if let Some(xt) = xt_opt {
                let hash = xt
                    .strip_prefix("urn:btih:")
                    .or_else(|| xt.strip_prefix("urn:btmh:"))
                    .unwrap_or(&xt);
                let short_hash = &hash[..8.min(hash.len())];
                format!("torrent-{short_hash}")
            } else {
                "torrent-download".to_string()
            };

            return Ok(ProbeResult {
                url: url_str.to_string(),
                final_url: url_str.to_string(),
                file_name,
                content_type: Some("application/x-bittorrent".into()),
                size: None,
                accept_ranges: false,
                etag: None,
                last_modified: None,
                mode: StreamMode::Chunked,
                kind: DownloadKind::Magnet,
                suggested_category_id: "torrents".into(),
                suggested_dir: String::new(),
                is_duplicate_of: None,
                media_formats: Vec::new(),
                torrent_files: Vec::new(),
            });
        }
        "ftp" | "ftps" | "sftp" => {
            let kind = classify_download_kind(url_str, None);
            let file_name = filename_from_url(url_str);
            return Ok(ProbeResult {
                url: url_str.to_string(),
                final_url: url_str.to_string(),
                file_name,
                content_type: None,
                size: None,
                accept_ranges: true,
                etag: None,
                last_modified: None,
                mode: StreamMode::Single,
                kind,
                suggested_category_id: "other".into(),
                suggested_dir: String::new(),
                is_duplicate_of: None,
                media_formats: Vec::new(),
                torrent_files: Vec::new(),
            });
        }
        "http" | "https" => {}
        other => {
            return Err(FluxaError::InvalidUrl(format!(
                "Unsupported scheme: {other}"
            )));
        }
    }

    let client = build_http_client(
        proxy,
        HttpClientOptions {
            headers: Some(headers),
            cookies,
            user_agent,
            referer,
            redirect_limit: Some(10),
            connect_timeout: Some(Duration::from_secs(10)),
            timeout: Some(Duration::from_secs(20)),
            no_gzip: true,
            ..HttpClientOptions::default()
        },
    )?;

    let head_resp = client.head(url_str).send().await;

    let mut final_url = url_str.to_string();
    let mut size: Option<u64> = None;
    let mut accept_ranges = false;
    let mut disp_filename: Option<String> = None;
    let mut content_type: Option<String> = None;
    let mut etag: Option<String> = None;
    let mut last_modified: Option<String> = None;
    let mut head_succeeded = false;
    let mut need_range_probe = true;

    if let Ok(resp) = head_resp {
        if resp.status().is_success() {
            head_succeeded = true;
            final_url = resp.url().to_string();
            let hdrs = resp.headers();
            size = hdrs
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());
            let ar = hdrs
                .get(reqwest::header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if ar.eq_ignore_ascii_case("bytes") {
                accept_ranges = true;
                if size.is_some() {
                    need_range_probe = false;
                }
            } else if ar.eq_ignore_ascii_case("none") || size == Some(0) {
                accept_ranges = false;
                need_range_probe = false;
            }
            disp_filename = hdrs
                .get(reqwest::header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_disposition_filename);
            content_type = hdrs
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            etag = hdrs
                .get(reqwest::header::ETAG)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            last_modified = hdrs
                .get(reqwest::header::LAST_MODIFIED)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
        }
    }

    // Fallback or range verification: GET with Range: bytes=0-0
    if need_range_probe {
        let get_resp = client
            .get(&final_url)
            .header(reqwest::header::RANGE, "bytes=0-0")
            .send()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?;

        let status = get_resp.status();
        if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::GONE {
            return Err(FluxaError::LinkExpired {
                status: status.as_u16(),
                url: final_url,
            });
        }
        // If HEAD already succeeded and the optional Range probe returns 416/400/501
        // (e.g., 0-byte resource or server rejecting Range header), keep HEAD metadata.
        if head_succeeded
            && matches!(
                status,
                reqwest::StatusCode::RANGE_NOT_SATISFIABLE
                    | reqwest::StatusCode::BAD_REQUEST
                    | reqwest::StatusCode::NOT_IMPLEMENTED
            )
        {
            accept_ranges = false;
        } else if !status.is_success() {
            return Err(FluxaError::HttpStatus {
                status: status.as_u16(),
                message: status.canonical_reason().unwrap_or("HTTP Error").into(),
            });
        } else {
            final_url = get_resp.url().to_string();
            let hdrs = get_resp.headers();

            if status == reqwest::StatusCode::PARTIAL_CONTENT {
                accept_ranges = true;
                if let Some(cr) = hdrs
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                {
                    if let Some(total) = parse_total_from_content_range(cr) {
                        size = Some(total);
                    }
                }
            } else {
                let ar = hdrs
                    .get(reqwest::header::ACCEPT_RANGES)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                accept_ranges = ar.eq_ignore_ascii_case("bytes");
                if size.is_none() {
                    size = hdrs
                        .get(reqwest::header::CONTENT_LENGTH)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse::<u64>().ok());
                }
            }

            if disp_filename.is_none() {
                disp_filename = hdrs
                    .get(reqwest::header::CONTENT_DISPOSITION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_content_disposition_filename);
            }
            if content_type.is_none() {
                content_type = hdrs
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());
            }
            if etag.is_none() {
                etag = hdrs
                    .get(reqwest::header::ETAG)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());
            }
            if last_modified.is_none() {
                last_modified = hdrs
                    .get(reqwest::header::LAST_MODIFIED)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());
            }
        }
    }

    let file_name = disp_filename.unwrap_or_else(|| filename_from_url(&final_url));
    let mode = match (accept_ranges, size) {
        (true, Some(s)) if s > 0 => StreamMode::Segmented,
        (_, Some(_)) => StreamMode::Single,
        _ => StreamMode::Chunked,
    };
    let kind = classify_download_kind(&final_url, content_type.as_deref());

    Ok(ProbeResult {
        url: url_str.to_string(),
        final_url,
        file_name,
        content_type,
        size,
        accept_ranges,
        etag,
        last_modified,
        mode,
        kind,
        suggested_category_id: "other".into(),
        suggested_dir: String::new(),
        is_duplicate_of: None,
        media_formats: Vec::new(),
        torrent_files: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluxa_testserver::TestServerHandle;

    #[test]
    fn rfc6266_filename_parser_handles_utf8_and_quoted() {
        assert_eq!(
            parse_content_disposition_filename(
                "attachment; filename=\"fallback.zip\"; filename*=UTF-8''my%20archive%202026.zip"
            ),
            Some("my archive 2026.zip".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=\"setup_v1.0.exe\""),
            Some("setup_v1.0.exe".to_string())
        );
    }

    #[tokio::test]
    async fn probe_detects_segmented_norange_chunked_and_redirects() {
        let srv = TestServerHandle::start().await;
        let no_proxy = ProxyConfig::none();

        let p_range = probe_url(
            &srv.url("/range/1048576"),
            &BTreeMap::new(),
            None,
            None,
            None,
            Some(&no_proxy),
        )
        .await
        .unwrap();
        assert_eq!(p_range.size, Some(1048576));
        assert!(p_range.accept_ranges);
        assert_eq!(p_range.mode, StreamMode::Segmented);
        assert_eq!(p_range.file_name, "test-1048576.bin");

        let p_norange = probe_url(
            &srv.url("/norange/4096"),
            &BTreeMap::new(),
            None,
            None,
            None,
            Some(&no_proxy),
        )
        .await
        .unwrap();
        assert_eq!(p_norange.size, Some(4096));
        assert!(!p_norange.accept_ranges);
        assert_eq!(p_norange.mode, StreamMode::Single);

        let p_chunked = probe_url(
            &srv.url("/chunked/2048"),
            &BTreeMap::new(),
            None,
            None,
            None,
            Some(&no_proxy),
        )
        .await
        .unwrap();
        assert_eq!(p_chunked.size, None);
        assert_eq!(p_chunked.mode, StreamMode::Chunked);

        let p_redir = probe_url(
            &srv.url("/redirect/3/8192"),
            &BTreeMap::new(),
            None,
            None,
            None,
            Some(&no_proxy),
        )
        .await
        .unwrap();
        assert_eq!(p_redir.size, Some(8192));
        assert_eq!(p_redir.file_name, "final redirected file.bin");
    }

    #[tokio::test]
    async fn test_probe_magnet_extracts_dn_or_hash_and_never_magnet_download() {
        let res = probe_url(
            "magnet:?xt=urn:btih:dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c&dn=Big+Buck+Bunny",
            &BTreeMap::new(),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        assert_eq!(res.file_name, "Big Buck Bunny");
        assert_ne!(res.file_name, "magnet-download");
    }
}
