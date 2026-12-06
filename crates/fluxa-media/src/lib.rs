//! HLS (`.m3u8`), DASH (`.mpd`), `yt-dlp`, and `ffmpeg` media subsystem.
//! Blueprint §4.5 & Phase 5.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use aes::Aes128;
use cipher::{BlockDecrypt, KeyInit};
use fluxa_common::{
    AppSettings, FluxaError, FluxaResult, MediaFormatOption, MediaProbeFormat, MediaProbeResult,
    ProxyConfig, SidecarStatus, SidecarsStatus,
};
use fluxa_engine::{build_http_client, HierarchicalLimiter, HttpClientOptions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsVariant {
    pub uri: String,
    pub bandwidth: u64,
    pub resolution: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsEncryptionKey {
    pub uri: String,
    pub iv: Option<[u8; 16]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsMediaPlaylist {
    pub init_map_uri: Option<String>,
    pub key: Option<HlsEncryptionKey>,
    pub media_sequence: u64,
    pub segments: Vec<String>,
    pub segment_keys: Vec<Option<HlsEncryptionKey>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedHlsManifest {
    Master(Vec<HlsVariant>),
    Media(HlsMediaPlaylist),
}

/// Parses an HLS `.m3u8` manifest (master or media playlist) and resolves relative URLs against `base_url`.
pub fn parse_hls_manifest(base_url: &str, text: &str) -> FluxaResult<ParsedHlsManifest> {
    let base = Url::parse(base_url).map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;
    let trimmed_bom = text.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = trimmed_bom.lines().map(|l| l.trim()).collect();

    if !lines.iter().any(|l| l.starts_with("#EXTM3U")) {
        return Err(FluxaError::Protocol(
            "Invalid HLS manifest: missing #EXTM3U header".into(),
        ));
    }

    if lines
        .iter()
        .any(|l| l.starts_with("#EXT-X-STREAM-INF:"))
    {
        let mut variants = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
                let bandwidth = extract_m3u8_attr(attrs, "BANDWIDTH")
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
                let resolution = extract_m3u8_attr(attrs, "RESOLUTION");
                let name = extract_m3u8_attr(attrs, "NAME");
                i += 1;
                while i < lines.len() && (lines[i].is_empty() || lines[i].starts_with('#')) {
                    i += 1;
                }
                if i < lines.len() {
                    let resolved = resolve_url(&base, lines[i])?;
                    variants.push(HlsVariant {
                        uri: resolved,
                        bandwidth,
                        resolution,
                        name,
                    });
                }
            }
            i += 1;
        }
        variants.sort_by_key(|a| std::cmp::Reverse(a.bandwidth));
        return Ok(ParsedHlsManifest::Master(variants));
    }

    let mut init_map_uri = None;
    let mut first_key = None;
    let mut current_key: Option<HlsEncryptionKey> = None;
    let mut media_sequence = 0u64;
    let mut segments = Vec::new();
    let mut segment_keys = Vec::new();

    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some(seq_s) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            media_sequence = seq_s.trim().parse::<u64>().unwrap_or(0);
        } else if let Some(map_attrs) = line.strip_prefix("#EXT-X-MAP:") {
            if let Some(u) = extract_m3u8_attr(map_attrs, "URI") {
                init_map_uri = Some(resolve_url(&base, &u)?);
            }
        } else if let Some(key_attrs) = line.strip_prefix("#EXT-X-KEY:") {
            let method = extract_m3u8_attr(key_attrs, "METHOD").unwrap_or_default();
            if method.eq_ignore_ascii_case("NONE") {
                current_key = None;
            } else if method.eq_ignore_ascii_case("AES-128") {
                if let Some(u) = extract_m3u8_attr(key_attrs, "URI") {
                    let iv = extract_m3u8_attr(key_attrs, "IV").and_then(|iv_s| {
                        let clean = iv_s.trim_start_matches("0x").trim_start_matches("0X");
                        let bytes = hex::decode(clean).ok()?;
                        bytes.try_into().ok()
                    });
                    let parsed_key = HlsEncryptionKey {
                        uri: resolve_url(&base, &u)?,
                        iv,
                    };
                    if first_key.is_none() {
                        first_key = Some(parsed_key.clone());
                    }
                    current_key = Some(parsed_key);
                }
            }
        } else if !line.starts_with('#') {
            segments.push(resolve_url(&base, line)?);
            segment_keys.push(current_key.clone());
        }
    }

    Ok(ParsedHlsManifest::Media(HlsMediaPlaylist {
        init_map_uri,
        key: first_key,
        media_sequence,
        segments,
        segment_keys,
    }))
}

fn resolve_url(base: &Url, rel: &str) -> FluxaResult<String> {
    base.join(rel)
        .map(|u| u.to_string())
        .map_err(|e| FluxaError::InvalidUrl(e.to_string()))
}

fn extract_m3u8_attr(attrs: &str, key: &str) -> Option<String> {
    // Quote-aware comma splitting so URI="a,b" or NAME="1080p, High" are never truncated.
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut start = 0usize;
    for (idx, ch) in attrs.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                parts.push(&attrs[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&attrs[start..]);

    for part in parts {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k.trim().eq_ignore_ascii_case(key) {
                return Some(v.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

/// Decrypts an AES-128-CBC encrypted HLS segment (RFC 8216) using PKCS#7 unpadding.
pub fn decrypt_aes128_cbc_segment(
    ciphertext: &[u8],
    key: &[u8; 16],
    iv: &[u8; 16],
) -> FluxaResult<Vec<u8>> {
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        return Err(FluxaError::Protocol(
            "AES-128-CBC segment length must be a non-zero multiple of 16".into(),
        ));
    }

    let cipher = Aes128::new(key.into());
    let mut out = ciphertext.to_vec();
    let mut prev_block = *iv;

    for chunk in out.as_chunks_mut::<16>().0 {
        let mut cur_cipher = [0u8; 16];
        cur_cipher.copy_from_slice(chunk);
        let block = cipher::generic_array::GenericArray::from_mut_slice(chunk);
        cipher.decrypt_block(block);
        for (b, p) in chunk.iter_mut().zip(prev_block.iter()) {
            *b ^= *p;
        }
        prev_block = cur_cipher;
    }

    // Validate and strip PKCS#7 padding
    let pad_len = *out.last().unwrap() as usize;
    if pad_len == 0 || pad_len > 16 || pad_len > out.len() {
        return Err(FluxaError::Protocol("Invalid PKCS#7 padding in HLS segment".into()));
    }
    if !out[out.len() - pad_len..].iter().all(|&b| b as usize == pad_len) {
        return Err(FluxaError::Protocol("Corrupted PKCS#7 padding in HLS segment".into()));
    }
    out.truncate(out.len() - pad_len);
    Ok(out)
}

/// Parses an MPEG-DASH `.mpd` XML manifest into selectable `MediaFormatOption` representations.
pub fn parse_dash_mpd_formats(xml_text: &str) -> FluxaResult<Vec<MediaFormatOption>> {
    let doc = roxmltree::Document::parse(xml_text)
        .map_err(|e| FluxaError::Protocol(format!("Invalid DASH MPD XML: {e}")))?;

    let mut formats = Vec::new();
    for rep in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("Representation"))
    {
        let id = rep.attribute("id").unwrap_or("default").to_string();
        let bw = rep
            .attribute("bandwidth")
            .and_then(|b| b.parse::<u64>().ok())
            .unwrap_or(0);
        let width = rep.attribute("width");
        let height = rep.attribute("height");
        let codecs = rep.attribute("codecs").map(|s| s.to_string());
        let mime = rep
            .attribute("mimeType")
            .or_else(|| rep.parent().and_then(|p| p.attribute("mimeType")))
            .unwrap_or("video/mp4");
        let is_audio = mime.starts_with("audio/");
        let resolution = match (width, height) {
            (Some(w), Some(h)) => Some(format!("{w}x{h}")),
            _ => None,
        };
        let label = match &resolution {
            Some(res) => format!("{res} ({} kbps)", bw / 1000),
            None => format!("Audio ({} kbps)", bw / 1000),
        };

        formats.push(MediaFormatOption {
            format_id: id,
            label,
            container: if is_audio { "m4a".into() } else { "mp4".into() },
            resolution,
            fps: None,
            vcodec: if is_audio { None } else { codecs.clone() },
            acodec: if is_audio { codecs } else { None },
            filesize_approx: None,
            is_audio_only: is_audio,
        });
    }

    Ok(formats)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StreamResumeMeta {
    pub completed_segments: usize,
    pub downloaded_bytes: u64,
}

fn load_stream_meta(meta_path: &Path) -> Option<StreamResumeMeta> {
    if !meta_path.is_file() {
        return None;
    }
    let data = std::fs::read(meta_path).ok()?;
    serde_json::from_slice(&data).ok()
}

fn save_stream_meta(meta_path: &Path, meta: &StreamResumeMeta) {
    if let Ok(data) = serde_json::to_vec(meta) {
        let _ = std::fs::write(meta_path, data);
    }
}

fn parse_iso8601_duration(s: &str) -> Option<f64> {
    let s = s.trim().trim_start_matches('P').trim_start_matches('p');
    let s = s.trim_start_matches('T').trim_start_matches('t');
    let mut total = 0.0;
    let mut cur = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() || c == '.' {
            cur.push(c);
        } else {
            let val: f64 = cur.parse().ok()?;
            cur.clear();
            match c {
                'H' | 'h' => total += val * 3600.0,
                'M' | 'm' => total += val * 60.0,
                'S' | 's' => total += val,
                _ => {}
            }
        }
    }
    if total > 0.0 {
        Some(total)
    } else {
        None
    }
}

#[derive(Debug, Clone)]
pub struct DashStreamSpec {
    pub init_url: Option<String>,
    pub segment_urls: Vec<String>,
}

/// Parses representation segment URLs from a DASH MPD manifest.
pub fn parse_dash_manifest_segments(
    mpd_url: &str,
    xml_text: &str,
    preferred_id: Option<&str>,
) -> FluxaResult<DashStreamSpec> {
    let doc = roxmltree::Document::parse(xml_text)
        .map_err(|e| FluxaError::Protocol(format!("Invalid DASH MPD XML: {e}")))?;
    let base = Url::parse(mpd_url).map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;

    let all_reps: Vec<_> = doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("Representation"))
        .collect();
    if all_reps.is_empty() {
        return Err(FluxaError::Protocol("No Representation found in DASH MPD".into()));
    }

    let rep = if let Some(target_id) = preferred_id {
        all_reps
            .iter()
            .find(|r| r.attribute("id") == Some(target_id))
            .or_else(|| all_reps.first())
            .copied()
            .unwrap()
    } else {
        all_reps[0]
    };

    // Resolve hierarchical <BaseURL> from MPD -> Period -> AdaptationSet -> Representation
    let mut ancestors = Vec::new();
    let mut cur = Some(rep);
    while let Some(node) = cur {
        ancestors.push(node);
        cur = node.parent();
    }
    ancestors.reverse();
    let mut effective_base = base.clone();
    for anc in ancestors {
        if let Some(base_text) = anc
            .children()
            .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("BaseURL"))
            .and_then(|n| n.text())
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
        {
            if let Ok(joined) = effective_base.join(base_text) {
                effective_base = joined;
            }
        }
    }

    let rep_id = rep.attribute("id").unwrap_or("default");

    let expand_dash_template = |tmpl: &str, num: u64, time: u64| -> String {
        let mut out = tmpl.replace("$RepresentationID$", rep_id);
        out = out.replace("$Number$", &num.to_string());
        out = out.replace("$Time$", &time.to_string());
        // Support printf-style width specifiers like `$Number%05d$` and `$Time%06d$`
        for (prefix, val) in [("$Number%", num), ("$Time%", time)] {
            while let Some(start) = out.find(prefix) {
                let rest = &out[start + prefix.len()..];
                let Some(end_rel) = rest.find('$') else {
                    break;
                };
                let fmt_spec = &rest[..end_rel];
                let width: usize = fmt_spec
                    .trim_end_matches(['d', 'u', 'i', 'x', 'X'])
                    .trim_start_matches('0')
                    .parse()
                    .unwrap_or(0);
                let formatted = if fmt_spec.starts_with('0') && width > 0 {
                    format!("{val:0width$}")
                } else {
                    val.to_string()
                };
                let end = start + prefix.len() + end_rel + 1;
                out.replace_range(start..end, &formatted);
            }
        }
        out.replace("$$", "$")
    };

    // Check for SegmentList in rep or parent AdaptationSet
    let seg_list_node = rep
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("SegmentList"))
        .or_else(|| {
            rep.parent().and_then(|p| {
                p.descendants()
                    .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("SegmentList"))
            })
        });

    if let Some(sl) = seg_list_node {
        let mut init_url = None;
        let mut segment_urls = Vec::new();

        for child in sl.children().filter(|n| n.is_element()) {
            if child.tag_name().name().eq_ignore_ascii_case("Initialization") {
                if let Some(src) = child.attribute("sourceURL") {
                    let resolved = effective_base
                        .join(src)
                        .map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;
                    init_url = Some(resolved.to_string());
                }
            } else if child.tag_name().name().eq_ignore_ascii_case("SegmentURL") {
                if let Some(media) = child.attribute("media") {
                    let resolved = effective_base
                        .join(media)
                        .map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;
                    segment_urls.push(resolved.to_string());
                }
            }
        }

        return Ok(DashStreamSpec {
            init_url,
            segment_urls,
        });
    }

    // Check for SegmentTemplate in rep or parent AdaptationSet
    let seg_tmpl_node = rep
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("SegmentTemplate"))
        .or_else(|| {
            rep.parent().and_then(|p| {
                p.descendants()
                    .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("SegmentTemplate"))
            })
        });

    if let Some(st) = seg_tmpl_node {
        let init_tmpl = st.attribute("initialization");
        let media_tmpl = st
            .attribute("media")
            .ok_or_else(|| FluxaError::Protocol("SegmentTemplate missing media attr".into()))?;
        let start_number: u64 = st
            .attribute("startNumber")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1);
        let timescale: f64 = st
            .attribute("timescale")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(1.0)
            .max(1.0);
        let total_dur_sec_opt = doc
            .root_element()
            .attribute("mediaPresentationDuration")
            .and_then(parse_iso8601_duration);

        let init_url = init_tmpl.and_then(|tmpl| {
            let expanded = expand_dash_template(tmpl, start_number, 0);
            effective_base.join(&expanded).ok().map(|u| u.to_string())
        });

        const MAX_DASH_SEGMENTS: usize = 50_000;
        let mut segment_urls = Vec::new();
        if let Some(timeline) = st.descendants().find(|n| {
            n.is_element() && n.tag_name().name().eq_ignore_ascii_case("SegmentTimeline")
        }) {
            let mut num = start_number;
            let mut current_time: u64 = 0;
            let s_nodes: Vec<_> = timeline
                .children()
                .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("S"))
                .collect();
            for (i, s) in s_nodes.iter().enumerate() {
                if let Some(t) = s.attribute("t").and_then(|v| v.parse::<u64>().ok()) {
                    current_time = t;
                }
                let d: u64 = s.attribute("d").and_then(|v| v.parse().ok()).unwrap_or(0);
                let r_raw: i64 = s.attribute("r").and_then(|v| v.parse().ok()).unwrap_or(0);
                let repeats: u64 = if r_raw < 0 {
                    let target_end_time: u64 = s_nodes
                        .get(i + 1)
                        .and_then(|next| next.attribute("t").and_then(|v| v.parse::<u64>().ok()))
                        .or_else(|| total_dur_sec_opt.map(|sec| (sec * timescale).ceil() as u64))
                        .unwrap_or(current_time.saturating_add(d));
                    if d > 0 && target_end_time > current_time {
                        let total_count = (target_end_time - current_time).div_ceil(d);
                        total_count.saturating_sub(1)
                    } else {
                        0
                    }
                } else {
                    r_raw as u64
                };

                for _ in 0..=repeats {
                    if segment_urls.len() >= MAX_DASH_SEGMENTS {
                        break;
                    }
                    let expanded = expand_dash_template(media_tmpl, num, current_time);
                    if let Ok(u) = effective_base.join(&expanded) {
                        segment_urls.push(u.to_string());
                    }
                    num = num.saturating_add(1);
                    current_time = current_time.saturating_add(d);
                }
            }
        } else {
            let duration: f64 = st.attribute("duration").and_then(|s| s.parse().ok()).unwrap_or(1.0);
            let seg_dur_sec = duration / timescale;

            let total_dur_sec = total_dur_sec_opt.unwrap_or(seg_dur_sec * 5.0);

            let count = if seg_dur_sec > 0.0 && seg_dur_sec.is_finite() {
                ((total_dur_sec / seg_dur_sec).ceil() as u64).min(MAX_DASH_SEGMENTS as u64)
            } else {
                1
            };

            let d_units = duration.max(0.0) as u64;
            for idx in 0..count {
                let num = start_number + idx;
                let expanded = expand_dash_template(media_tmpl, num, idx.saturating_mul(d_units));
                if let Ok(u) = effective_base.join(&expanded) {
                    segment_urls.push(u.to_string());
                }
            }
        }

        return Ok(DashStreamSpec {
            init_url,
            segment_urls,
        });
    }

    Err(FluxaError::Protocol(
        "DASH manifest has neither SegmentList nor SegmentTemplate".into(),
    ))
}

async fn fetch_checked_response(client: &reqwest::Client, url: &str) -> FluxaResult<reqwest::Response> {
    let mut attempts = 0u8;
    loop {
        let resp = client
            .get(url)
            .send()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::GONE {
            return Err(FluxaError::LinkExpired {
                status: status.as_u16(),
                url: url.to_string(),
            });
        }
        let code = status.as_u16();
        if matches!(code, 429 | 500 | 502 | 503 | 504) && attempts < 2 {
            attempts += 1;
            tokio::time::sleep(std::time::Duration::from_millis(250 * u64::from(attempts))).await;
            continue;
        }
        return Err(FluxaError::HttpStatus {
            status: code,
            message: format!("Stream fetch HTTP {status} for {url}"),
        });
    }
}

/// Downloads an HLS stream (handling master playlist selection and AES-128 decryption)
/// with segment-level pause & resume and writes/muxes the output file.
#[allow(clippy::too_many_arguments)]
pub async fn download_hls_stream<F1, F2, F3>(
    manifest_url: &str,
    preferred_variant_id: Option<&str>,
    headers: &BTreeMap<String, String>,
    cookies: Option<&str>,
    proxy: Option<&ProxyConfig>,
    output_path: &Path,
    limiter: &HierarchicalLimiter,
    is_paused: F1,
    is_cancelled: F2,
    on_progress: F3,
) -> FluxaResult<u64>
where
    F1: Fn() -> bool + Send + 'static,
    F2: Fn() -> bool + Send + 'static,
    F3: FnMut(u64, usize, usize) + Send,
{
    download_hls_stream_with_ffmpeg(
        manifest_url,
        preferred_variant_id,
        headers,
        cookies,
        proxy,
        false,
        None,
        output_path,
        limiter,
        is_paused,
        is_cancelled,
        on_progress,
    )
    .await
}

/// Downloads an HLS stream using an optional resolved `ffmpeg` binary path and TLS setting.
#[allow(clippy::too_many_arguments)]
pub async fn download_hls_stream_with_ffmpeg<F1, F2, F3>(
    manifest_url: &str,
    preferred_variant_id: Option<&str>,
    headers: &BTreeMap<String, String>,
    cookies: Option<&str>,
    proxy: Option<&ProxyConfig>,
    ignore_tls_errors: bool,
    ffmpeg_bin: Option<&Path>,
    output_path: &Path,
    limiter: &HierarchicalLimiter,
    is_paused: F1,
    is_cancelled: F2,
    mut on_progress: F3,
) -> FluxaResult<u64>
where
    F1: Fn() -> bool + Send + 'static,
    F2: Fn() -> bool + Send + 'static,
    F3: FnMut(u64, usize, usize) + Send,
{
    let client = build_http_client(
        proxy,
        HttpClientOptions {
            headers: Some(headers),
            cookies,
            ignore_tls_errors,
            ..HttpClientOptions::default()
        },
    )?;

    let initial_text = fetch_checked_response(&client, manifest_url)
        .await?
        .text()
        .await
        .map_err(|e| FluxaError::Network(e.to_string()))?;

    let playlist = match parse_hls_manifest(manifest_url, &initial_text)? {
        ParsedHlsManifest::Media(pl) => pl,
        ParsedHlsManifest::Master(variants) => {
            let chosen = preferred_variant_id
                .and_then(|id| {
                    variants.iter().find(|v| {
                        v.name.as_deref() == Some(id) || v.resolution.as_deref() == Some(id)
                    })
                })
                .or_else(|| variants.first())
                .ok_or_else(|| FluxaError::Protocol("Empty HLS master playlist".into()))?;

            let sub_text = fetch_checked_response(&client, &chosen.uri)
                .await?
                .text()
                .await
                .map_err(|e| FluxaError::Network(e.to_string()))?;
            match parse_hls_manifest(&chosen.uri, &sub_text)? {
                ParsedHlsManifest::Media(pl) => pl,
                ParsedHlsManifest::Master(_) => {
                    return Err(FluxaError::Protocol("Nested HLS master playlists".into()))
                }
            }
        }
    };

    let mut key_cache: BTreeMap<String, [u8; 16]> = BTreeMap::new();

    let meta_path = output_path.with_extension("fluxa-hls.meta");
    let ts_temp = output_path.with_extension("fluxa-hls.ts");
    if let Some(parent) = ts_temp.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let mut meta = if meta_path.exists() && ts_temp.exists() {
        load_stream_meta(&meta_path).unwrap_or_default()
    } else {
        StreamResumeMeta::default()
    };

    let mut out_file = if meta.completed_segments == 0 {
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&ts_temp)?
    } else {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&ts_temp)?
    };

    let mut total_bytes = meta.downloaded_bytes;

    if meta.completed_segments == 0 {
        if let Some(ref init_uri) = playlist.init_map_uri {
            if is_paused() || is_cancelled() {
                return Err(FluxaError::Cancelled);
            }
            let init_bytes = fetch_checked_response(&client, init_uri)
                .await?
                .bytes()
                .await
                .map_err(|e| FluxaError::Network(e.to_string()))?;
            limiter.acquire(init_bytes.len()).await;
            out_file.write_all(&init_bytes)?;
            total_bytes += init_bytes.len() as u64;
            meta.downloaded_bytes = total_bytes;
            save_stream_meta(&meta_path, &meta);
        }
    }

    let total_segs = playlist.segments.len();
    for (idx, seg_url) in playlist.segments.iter().enumerate() {
        if idx < meta.completed_segments {
            continue;
        }

        if is_paused() || is_cancelled() {
            out_file.flush()?;
            return Err(FluxaError::Cancelled);
        }

        let raw = fetch_checked_response(&client, seg_url)
            .await?
            .bytes()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?;
        limiter.acquire(raw.len()).await;

        let seg_key = playlist
            .segment_keys
            .get(idx)
            .and_then(|k| k.as_ref())
            .or(playlist.key.as_ref());

        let payload = if let Some(k) = seg_key {
            let key_arr = if let Some(cached) = key_cache.get(&k.uri) {
                *cached
            } else {
                let key_bytes = fetch_checked_response(&client, &k.uri)
                    .await?
                    .bytes()
                    .await
                    .map_err(|e| FluxaError::Network(e.to_string()))?;
                let arr: [u8; 16] = key_bytes
                    .as_ref()
                    .try_into()
                    .map_err(|_| FluxaError::Protocol("HLS AES-128 key must be 16 bytes".into()))?;
                key_cache.insert(k.uri.clone(), arr);
                arr
            };
            let iv = k.iv.unwrap_or_else(|| {
                let seq = playlist.media_sequence + idx as u64;
                let mut iv_bytes = [0u8; 16];
                iv_bytes[8..16].copy_from_slice(&seq.to_be_bytes());
                iv_bytes
            });
            decrypt_aes128_cbc_segment(&raw, &key_arr, &iv)?
        } else {
            raw.to_vec()
        };

        out_file.write_all(&payload)?;
        total_bytes += payload.len() as u64;
        meta.completed_segments = idx + 1;
        meta.downloaded_bytes = total_bytes;
        save_stream_meta(&meta_path, &meta);

        on_progress(total_bytes, idx + 1, total_segs);

        if is_paused() || is_cancelled() {
            out_file.flush()?;
            return Err(FluxaError::Cancelled);
        }
    }
    out_file.flush()?;
    drop(out_file);
    let _ = std::fs::remove_file(&meta_path);

    // If output extension is .mp4 or .mkv and ffmpeg is available, remux with `-c copy`;
    // otherwise move the assembled stream directly.
    let ext = output_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("ts")
        .to_ascii_lowercase();
    if (ext == "mp4" || ext == "mkv")
        && mux_with_ffmpeg_bin(&ts_temp, output_path, ffmpeg_bin)
            .await
            .is_ok()
    {
        let _ = std::fs::remove_file(&ts_temp);
    } else {
        if output_path.exists() {
            let _ = std::fs::remove_file(output_path);
        }
        if std::fs::rename(&ts_temp, output_path).is_err() {
            std::fs::copy(&ts_temp, output_path)?;
            let _ = std::fs::remove_file(&ts_temp);
        }
    }

    Ok(total_bytes)
}

/// Downloads a DASH stream representation segments with segment-level pause & resume
/// and remuxes with ffmpeg or moves the output file.
#[allow(clippy::too_many_arguments)]
pub async fn download_dash_stream<F1, F2, F3>(
    manifest_url: &str,
    preferred_representation_id: Option<&str>,
    headers: &BTreeMap<String, String>,
    cookies: Option<&str>,
    proxy: Option<&ProxyConfig>,
    output_path: &Path,
    limiter: &HierarchicalLimiter,
    is_paused: F1,
    is_cancelled: F2,
    on_progress: F3,
) -> FluxaResult<u64>
where
    F1: Fn() -> bool + Send + 'static,
    F2: Fn() -> bool + Send + 'static,
    F3: FnMut(u64, usize, usize) + Send,
{
    download_dash_stream_with_ffmpeg(
        manifest_url,
        preferred_representation_id,
        headers,
        cookies,
        proxy,
        false,
        None,
        output_path,
        limiter,
        is_paused,
        is_cancelled,
        on_progress,
    )
    .await
}

/// Downloads a DASH stream using an optional resolved `ffmpeg` binary path and TLS setting.
#[allow(clippy::too_many_arguments)]
pub async fn download_dash_stream_with_ffmpeg<F1, F2, F3>(
    manifest_url: &str,
    preferred_representation_id: Option<&str>,
    headers: &BTreeMap<String, String>,
    cookies: Option<&str>,
    proxy: Option<&ProxyConfig>,
    ignore_tls_errors: bool,
    ffmpeg_bin: Option<&Path>,
    output_path: &Path,
    limiter: &HierarchicalLimiter,
    is_paused: F1,
    is_cancelled: F2,
    mut on_progress: F3,
) -> FluxaResult<u64>
where
    F1: Fn() -> bool + Send + 'static,
    F2: Fn() -> bool + Send + 'static,
    F3: FnMut(u64, usize, usize) + Send,
{
    let client = build_http_client(
        proxy,
        HttpClientOptions {
            headers: Some(headers),
            cookies,
            ignore_tls_errors,
            ..HttpClientOptions::default()
        },
    )?;

    let xml_text = fetch_checked_response(&client, manifest_url)
        .await?
        .text()
        .await
        .map_err(|e| FluxaError::Network(e.to_string()))?;

    let spec = parse_dash_manifest_segments(manifest_url, &xml_text, preferred_representation_id)?;

    let meta_path = output_path.with_extension("fluxa-dash.meta");
    let m4s_temp = output_path.with_extension("fluxa-dash-video.m4s");
    if let Some(parent) = m4s_temp.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let mut meta = if meta_path.exists() && m4s_temp.exists() {
        load_stream_meta(&meta_path).unwrap_or_default()
    } else {
        StreamResumeMeta::default()
    };

    let mut out_file = if meta.completed_segments == 0 {
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&m4s_temp)?
    } else {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&m4s_temp)?
    };

    let mut total_bytes = meta.downloaded_bytes;

    if meta.completed_segments == 0 {
        if let Some(ref init_url) = spec.init_url {
            if is_paused() || is_cancelled() {
                return Err(FluxaError::Cancelled);
            }
            let init_bytes = fetch_checked_response(&client, init_url)
                .await?
                .bytes()
                .await
                .map_err(|e| FluxaError::Network(e.to_string()))?;
            limiter.acquire(init_bytes.len()).await;
            out_file.write_all(&init_bytes)?;
            total_bytes += init_bytes.len() as u64;
            meta.downloaded_bytes = total_bytes;
            save_stream_meta(&meta_path, &meta);
        }
    }

    let total_segs = spec.segment_urls.len();
    for (idx, seg_url) in spec.segment_urls.iter().enumerate() {
        if idx < meta.completed_segments {
            continue;
        }

        if is_paused() || is_cancelled() {
            out_file.flush()?;
            return Err(FluxaError::Cancelled);
        }

        let raw = fetch_checked_response(&client, seg_url)
            .await?
            .bytes()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?;
        limiter.acquire(raw.len()).await;

        out_file.write_all(&raw)?;
        total_bytes += raw.len() as u64;
        meta.completed_segments = idx + 1;
        meta.downloaded_bytes = total_bytes;
        save_stream_meta(&meta_path, &meta);

        on_progress(total_bytes, idx + 1, total_segs);

        if is_paused() || is_cancelled() {
            out_file.flush()?;
            return Err(FluxaError::Cancelled);
        }
    }

    out_file.flush()?;
    drop(out_file);
    let _ = std::fs::remove_file(&meta_path);

    if mux_with_ffmpeg_bin(&m4s_temp, output_path, ffmpeg_bin)
        .await
        .is_ok()
    {
        let _ = std::fs::remove_file(&m4s_temp);
    } else {
        if output_path.exists() {
            let _ = std::fs::remove_file(output_path);
        }
        if std::fs::rename(&m4s_temp, output_path).is_err() {
            std::fs::copy(&m4s_temp, output_path)?;
            let _ = std::fs::remove_file(&m4s_temp);
        }
    }

    Ok(total_bytes)
}

/// Merges separate video and audio stream files into `output_path` using ffmpeg.
pub async fn merge_video_audio_ffmpeg(
    video_path: &Path,
    audio_path: &Path,
    output_path: &Path,
) -> FluxaResult<()> {
    let ffmpeg_bin = resolve_sidecar_binary("ffmpeg");
    let mut cmd = Command::new(ffmpeg_bin);
    cmd.args([
        "-y",
        "-loglevel",
        "error",
        "-i",
        &video_path.to_string_lossy(),
        "-i",
        &audio_path.to_string_lossy(),
        "-c",
        "copy",
        &output_path.to_string_lossy(),
    ]);
    configure_no_window(&mut cmd);
    let child = cmd
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| FluxaError::Io(format!("Failed to invoke ffmpeg: {e}")))?;
    assign_child_to_job(&child);
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| FluxaError::Io(format!("Failed to wait for ffmpeg: {e}")))?;

    if !output.status.success() {
        return Err(FluxaError::Protocol("ffmpeg merge exited with error".into()));
    }
    Ok(())
}

/// Remuxes an input media stream into `output_path` using `ffmpeg -y -i <in> -c copy <out>`.
pub async fn mux_with_ffmpeg(input_path: &Path, output_path: &Path) -> FluxaResult<()> {
    mux_with_ffmpeg_bin(input_path, output_path, None).await
}

/// Remuxes an input media stream using a specific `ffmpeg` path if resolved, falling back to PATH.
pub async fn mux_with_ffmpeg_bin(
    input_path: &Path,
    output_path: &Path,
    ffmpeg_bin: Option<&Path>,
) -> FluxaResult<()> {
    let bin_owned = match ffmpeg_bin {
        Some(p) => p.to_path_buf(),
        None => resolve_sidecar_binary("ffmpeg"),
    };
    let mut cmd = Command::new(bin_owned);
    cmd.args([
        "-y",
        "-loglevel",
        "error",
        "-i",
        &input_path.to_string_lossy(),
        "-c",
        "copy",
        &output_path.to_string_lossy(),
    ]);
    configure_no_window(&mut cmd);
    let child = cmd
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| FluxaError::Io(format!("Failed to invoke ffmpeg: {e}")))?;
    assign_child_to_job(&child);
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| FluxaError::Io(format!("Failed to wait for ffmpeg: {e}")))?;

    if !output.status.success() {
        return Err(FluxaError::Protocol("ffmpeg mux exited with error".into()));
    }
    Ok(())
}

/// Applies `CREATE_NO_WINDOW` (0x08000000) on Windows and `.kill_on_drop(true)` on all platforms.
#[inline]
pub fn configure_no_window(cmd: &mut Command) {
    cmd.kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000);
    }
}

/// Assigns a spawned sidecar child process to a process-wide Windows Job Object configured with
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, guaranteeing no orphan `yt-dlp`/`ffmpeg` processes
/// survive if Fluxa exits or crashes.
pub fn assign_child_to_job(child: &tokio::process::Child) {
    #[cfg(windows)]
    {
        use std::sync::OnceLock;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };

        static SIDECAR_JOB: OnceLock<isize> = OnceLock::new();
        let job_handle = *SIDECAR_JOB.get_or_init(|| unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return 0;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 {
                return 0;
            }
            job as isize
        });

        if job_handle != 0 {
            if let Some(raw_handle) = child.raw_handle() {
                unsafe {
                    let _ = AssignProcessToJobObject(
                        job_handle as windows_sys::Win32::Foundation::HANDLE,
                        raw_handle as windows_sys::Win32::Foundation::HANDLE,
                    );
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = child;
    }
}

static COOKIE_TEMP_DIR: std::sync::OnceLock<std::sync::Mutex<Option<PathBuf>>> =
    std::sync::OnceLock::new();

/// Configures `<data_dir>/cookies-tmp` as the directory for temporary Netscape cookie files
/// and sweeps any stale `fluxa_cookies_*.txt` files left behind by a previous unclean exit.
pub fn cleanup_stale_cookie_temp_files(data_dir: &Path) {
    let dir = data_dir.join("cookies-tmp");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("fluxa_cookies_") && name.ends_with(".txt") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let lock = COOKIE_TEMP_DIR.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(dir);
    }
}

/// Resolves a sidecar binary (`yt-dlp` or `ffmpeg`) in priority order:
/// 1. User-configured custom path in settings
/// 2. Alongside `fluxa.exe` (or `binaries/` subdirectory) or `<data_dir>/bin/`
/// 3. System `PATH`
pub fn resolve_sidecar(
    name: &str,
    user_configured_path: Option<&str>,
    data_dir: &Path,
) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) && !name.ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_string()
    };

    // Priority 1: User-configured path in Settings
    if let Some(custom) = user_configured_path {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            } else {
                return None;
            }
        }
    }

    // Priority 2: Alongside fluxa.exe or <data_dir>/bin/
    if let Ok(cur_exe) = std::env::current_exe() {
        if let Some(dir) = cur_exe.parent() {
            let candidate = dir.join(&exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
            let sub = dir.join("binaries").join(&exe_name);
            if sub.is_file() {
                return Some(sub);
            }
        }
    }
    let data_bin = data_dir.join("bin").join(&exe_name);
    if data_bin.is_file() {
        return Some(data_bin);
    }
    let data_root = data_dir.join(&exe_name);
    if data_root.is_file() {
        return Some(data_root);
    }

    // Priority 3: System PATH
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let p = dir.join(&exe_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    None
}

/// Resolves a sidecar binary (`yt-dlp`, `ffmpeg`, `7z`) from the app's `binaries/` folder or system `PATH`.
pub fn resolve_sidecar_binary(name: &str) -> PathBuf {
    resolve_sidecar(name, None, &PathBuf::from("."))
        .unwrap_or_else(|| {
            let exe_name = if cfg!(windows) && !name.ends_with(".exe") {
                format!("{name}.exe")
            } else {
                name.to_string()
            };
            PathBuf::from(exe_name)
        })
}

/// Queries version information for a sidecar binary.
pub async fn get_sidecar_status(
    name: &str,
    user_configured_path: Option<&str>,
    data_dir: &Path,
) -> SidecarStatus {
    let resolved = resolve_sidecar(name, user_configured_path, data_dir);
    match resolved {
        Some(bin_path) => {
            let mut cmd = Command::new(&bin_path);
            if name.starts_with("ffmpeg") {
                cmd.arg("-version");
            } else {
                cmd.arg("--version");
            }
            configure_no_window(&mut cmd);
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

            let version = match tokio::time::timeout(std::time::Duration::from_secs(5), cmd.output()).await {
                Ok(Ok(output)) if output.status.success() => {
                    let out_str = String::from_utf8_lossy(&output.stdout);
                    let first_line = out_str.lines().next().unwrap_or("").trim().to_string();
                    if first_line.is_empty() {
                        None
                    } else {
                        Some(first_line)
                    }
                }
                _ => None,
            };

            let available = version.is_some();
            SidecarStatus {
                available,
                path: Some(bin_path.to_string_lossy().to_string()),
                version,
            }
        }
        None => SidecarStatus {
            available: false,
            path: None,
            version: None,
        },
    }
}

/// Returns the status of both `yt-dlp` and `ffmpeg` sidecars.
pub async fn get_sidecars_status(settings: &AppSettings, data_dir: &Path) -> SidecarsStatus {
    let (yt_dlp, ffmpeg) = tokio::join!(
        get_sidecar_status("yt-dlp", settings.yt_dlp_path.as_deref(), data_dir),
        get_sidecar_status("ffmpeg", settings.ffmpeg_path.as_deref(), data_dir)
    );
    SidecarsStatus { yt_dlp, ffmpeg }
}

/// Creates a temporary Netscape-formatted cookie file, closes the write handle via
/// `.into_temp_path()` so external processes (`yt-dlp`) can read/replace it without
/// sharing violations, and deletes the file automatically when dropped.
pub fn create_netscape_cookie_file(
    cookie_str: &str,
    target_url: &str,
) -> FluxaResult<tempfile::TempPath> {
    let configured_dir = COOKIE_TEMP_DIR
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|g| g.clone());

    let mut builder = tempfile::Builder::new();
    builder.prefix("fluxa_cookies_").suffix(".txt");

    let mut temp = if let Some(dir) = configured_dir {
        let _ = std::fs::create_dir_all(&dir);
        builder.tempfile_in(&dir)
    } else {
        builder.tempfile()
    }
    .map_err(|e| FluxaError::Io(format!("Failed to create temporary cookie file: {e}")))?;

    let url_parsed = Url::parse(target_url).ok();
    let host = url_parsed
        .as_ref()
        .and_then(|u| u.host_str())
        .unwrap_or("localhost");
    let is_secure = url_parsed
        .as_ref()
        .map(|u| u.scheme() == "https")
        .unwrap_or(true);

    let host_lower = host.trim().to_ascii_lowercase();
    let is_ip = host_lower.parse::<std::net::IpAddr>().is_ok()
        || (host_lower.starts_with('[') && host_lower.ends_with(']'));
    let domain = if host_lower.starts_with('.') || host_lower == "localhost" || is_ip {
        host_lower
    } else if host_lower == "youtu.be"
        || host_lower.ends_with(".youtu.be")
        || host_lower == "youtube.com"
        || host_lower.ends_with(".youtube.com")
    {
        ".youtube.com".to_string()
    } else if let Some(stripped) = host_lower.strip_prefix("www.").or_else(|| host_lower.strip_prefix("m.")) {
        format!(".{stripped}")
    } else {
        format!(".{host_lower}")
    };

    let secure_flag = if is_secure { "TRUE" } else { "FALSE" };
    let expiry = 2147483647i64; // Jan 19, 2038

    let mut body = String::new();
    body.push_str("# Netscape HTTP Cookie File\n");
    body.push_str("# http://curl.haxx.se/rfc/cookie_spec.html\n");
    body.push_str("# This file was generated by Fluxa. Do not edit.\n\n");

    if cookie_str.starts_with("# Netscape") || cookie_str.contains('\t') {
        body.push_str(cookie_str);
    } else {
        for cookie_part in cookie_str.split(';') {
            let part = cookie_part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((name, val)) = part.split_once('=') {
                let name = name.trim();
                let val = val.trim();
                if !name.is_empty() {
                    body.push_str(&format!(
                        "{domain}\tTRUE\t/\t{secure_flag}\t{expiry}\t{name}\t{val}\n"
                    ));
                }
            }
        }
    }

    temp.write_all(body.as_bytes())
        .map_err(|e| FluxaError::Io(format!("Failed to write cookie file: {e}")))?;
    temp.flush()
        .map_err(|e| FluxaError::Io(format!("Failed to flush cookie file: {e}")))?;

    Ok(temp.into_temp_path())
}

#[derive(Debug, Deserialize)]
struct YtDlpJsonDump {
    pub title: Option<String>,
    pub uploader: Option<String>,
    pub duration: Option<f64>,
    pub thumbnail: Option<String>,
    pub webpage_url: Option<String>,
    #[serde(default)]
    pub formats: Vec<YtDlpFormatEntry>,
}

#[derive(Debug, Deserialize)]
struct YtDlpFormatEntry {
    pub format_id: String,
    pub ext: Option<String>,
    pub resolution: Option<String>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub fps: Option<f64>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub filesize: Option<u64>,
    pub filesize_approx: Option<u64>,
    pub format_note: Option<String>,
    pub abr: Option<f64>,
    #[allow(dead_code)]
    pub tbr: Option<f64>,
}

/// Parses the output of `yt-dlp --dump-single-json` into a clean, sorted `MediaProbeResult`.
pub fn parse_ytdlp_probe_json(json_str: &str, webpage_url: &str) -> FluxaResult<MediaProbeResult> {
    let dump: YtDlpJsonDump = serde_json::from_str(json_str)
        .map_err(|e| FluxaError::Protocol(format!("Invalid yt-dlp JSON: {e}")))?;

    let mut video_formats = Vec::new();
    let mut audio_formats = Vec::new();

    for f in dump.formats {
        let is_audio = (f.vcodec.as_deref() == Some("none") || f.vcodec.is_none())
            && f.acodec.as_deref() != Some("none")
            || f.resolution.as_deref() == Some("audio only");
        let is_video = !is_audio && f.vcodec.as_deref() != Some("none") && f.vcodec.is_some();

        if is_audio {
            let ext = f.ext.unwrap_or_else(|| "m4a".into());
            let label = if let Some(abr) = f.abr {
                format!("Audio ({} kbps, {})", abr.round() as u64, ext)
            } else {
                format!("Audio ({ext})")
            };
            audio_formats.push((
                f.abr.map(|v| v as u64).unwrap_or(0),
                f.filesize.or(f.filesize_approx).unwrap_or(0),
                MediaProbeFormat {
                    format_id: f.format_id,
                    label,
                    ext,
                    resolution: Some("audio only".into()),
                    fps: None,
                    filesize_approx: f.filesize.or(f.filesize_approx),
                    is_audio_only: true,
                    needs_ffmpeg_merge: false,
                },
            ));
        } else if is_video {
            let height = f.height.or_else(|| {
                f.resolution
                    .as_ref()
                    .and_then(|r| r.split('x').nth(1)?.parse::<u64>().ok())
            });
            let fps = f.fps.map(|v| v.round() as u32);
            let ext = f.ext.unwrap_or_else(|| "mp4".into());
            let needs_ffmpeg_merge = f.acodec.as_deref() == Some("none") || f.acodec.is_none();

            let fps_str = if let Some(fps_val) = fps {
                if fps_val > 30 {
                    format!("{fps_val}")
                } else {
                    "".to_string()
                }
            } else {
                "".to_string()
            };

            let label = if let Some(h) = height {
                if h >= 2160 {
                    format!("4K (2160p{fps_str}) ({ext})")
                } else if h >= 1440 {
                    format!("2K (1440p{fps_str}) ({ext})")
                } else {
                    format!("{h}p{fps_str} ({ext})")
                }
            } else if let Some(ref res) = f.resolution {
                format!("{res} ({ext})")
            } else {
                format!("{} ({ext})", f.format_note.as_deref().unwrap_or(&f.format_id))
            };

            let resolution = f.resolution.or_else(|| match (f.width, f.height) {
                (Some(w), Some(h)) => Some(format!("{w}x{h}")),
                (None, Some(h)) => Some(format!("{h}p")),
                _ => None,
            });

            video_formats.push((
                height.unwrap_or(0),
                fps.unwrap_or(0),
                if ext == "mp4" { 1 } else { 0 },
                f.filesize.or(f.filesize_approx).unwrap_or(0),
                MediaProbeFormat {
                    format_id: f.format_id,
                    label,
                    ext,
                    resolution,
                    fps,
                    filesize_approx: f.filesize.or(f.filesize_approx),
                    is_audio_only: false,
                    needs_ffmpeg_merge,
                },
            ));
        }
    }

    // Sort videos: highest height first, highest fps, mp4 preference, largest size
    video_formats.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| b.3.cmp(&a.3))
    });

    // Sort audios: highest bitrate first, largest size
    audio_formats.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    let mut formats: Vec<MediaProbeFormat> = video_formats.into_iter().map(|item| item.4).collect();
    formats.extend(audio_formats.into_iter().map(|item| item.2));

    Ok(MediaProbeResult {
        title: dump.title.unwrap_or_else(|| "Media Stream".into()),
        uploader: dump.uploader,
        duration_secs: dump.duration.map(|d| d as u64),
        thumbnail_url: dump.thumbnail,
        webpage_url: dump.webpage_url.unwrap_or_else(|| webpage_url.to_string()),
        formats,
    })
}

/// Validates that a media URL is a well-formed `http://` or `https://` URL and never starts with `-`
/// (preventing CLI option injection when passed to `yt-dlp`).
pub fn validate_http_media_url(url: &str) -> FluxaResult<Url> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return Err(FluxaError::InvalidUrl(
            "Media URL must be a valid http:// or https:// URL".into(),
        ));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|e| FluxaError::InvalidUrl(format!("Invalid media URL: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(FluxaError::InvalidUrl(format!(
            "Unsupported media URL scheme '{}'; only http and https are allowed",
            parsed.scheme()
        )));
    }
    Ok(parsed)
}

/// Validates a `yt-dlp` format selector (rejects empty strings, leading `-`, ASCII control
/// characters `\x00-\x1f`/`\x7f`, shell metacharacters `;`/`|`/`\``, or length `> 128`).
pub fn validate_ytdlp_format_id(fmt: &str) -> FluxaResult<&str> {
    let trimmed = fmt.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.starts_with('-') {
        return Err(FluxaError::SecurityViolation(format!(
            "Invalid yt-dlp format selector: '{trimmed}'"
        )));
    }
    let valid = trimmed
        .bytes()
        .all(|b| !(b < 0x20 || b == 0x7f || matches!(b, b';' | b'|' | b'`')));
    if !valid {
        return Err(FluxaError::SecurityViolation(format!(
            "Invalid characters in yt-dlp format selector: '{trimmed}'"
        )));
    }
    Ok(trimmed)
}

/// Probes a media URL with `yt-dlp` using smart cookie strategy and returns the structured `MediaProbeResult`.
pub async fn probe_media_url(
    url: &str,
    cookies: Option<&str>,
    referrer: Option<&str>,
    user_agent: Option<&str>,
    settings: &AppSettings,
    data_dir: &Path,
) -> FluxaResult<MediaProbeResult> {
    validate_http_media_url(url)?;
    let bin = resolve_sidecar("yt-dlp", settings.yt_dlp_path.as_deref(), data_dir)
        .ok_or_else(|| FluxaError::NotFound("yt-dlp not found — install yt-dlp or set its path in Settings -> Media Tools".into()))?;

    let has_cookies = cookies.filter(|s| !s.trim().is_empty()).is_some();
    let use_cookies = if has_cookies && should_skip_cookies_initially_for_ytdlp(url) {
        tracing::info!("[yt-dlp probe] YouTube URL detected; probing without cookies initially to avoid session/reload errors");
        false
    } else {
        has_cookies
    };

    let proxy_url_opt = format_ytdlp_proxy_arg(Some(&settings.proxy));

    let run_probe = |with_cookies: bool| {
        let bin = bin.clone();
        let url = url.to_string();
        let referrer = referrer.map(|s| s.to_string());
        let user_agent = user_agent.map(|s| s.to_string());
        let raw_cookies = cookies.map(|s| s.to_string());
        let proxy_url_opt = proxy_url_opt.clone();

        async move {
            let cookie_guard = if with_cookies {
                if let Some(cookie_str) = raw_cookies.as_deref().filter(|s| !s.trim().is_empty()) {
                    Some(create_netscape_cookie_file(cookie_str, &url)?)
                } else {
                    None
                }
            } else {
                None
            };

            let mut cmd = Command::new(&bin);
            cmd.args(["--dump-single-json", "--no-playlist", "--no-warnings"]);

            if let Some(ref p) = proxy_url_opt {
                cmd.arg("--proxy").arg(p);
            }
            if let Some(ref guard) = cookie_guard {
                cmd.arg("--cookies").arg(guard.as_os_str());
            }
            if let Some(ref ref_url) = referrer.as_ref().filter(|s| !s.trim().is_empty()) {
                cmd.arg("--referer").arg(ref_url);
            }
            if let Some(ref ua) = user_agent.as_ref().filter(|s| !s.trim().is_empty()) {
                cmd.arg("--user-agent").arg(ua);
            }

            cmd.arg("--").arg(&url);
            configure_no_window(&mut cmd);
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

            let child = cmd
                .spawn()
                .map_err(|e| FluxaError::Io(format!("Failed to execute yt-dlp: {e}")))?;
            assign_child_to_job(&child);
            let pid = child.id();
            let output = match tokio::time::timeout(
                std::time::Duration::from_secs(45),
                child.wait_with_output(),
            )
            .await
            {
                Ok(res) => res.map_err(|e| FluxaError::Io(format!("Failed to wait for yt-dlp: {e}")))?,
                Err(_) => {
                    if let Some(pid) = pid {
                        kill_process_tree(pid).await;
                    }
                    return Err(FluxaError::Network(
                        "yt-dlp media probe timed out after 45 seconds".into(),
                    ));
                }
            };

            Ok::<_, FluxaError>(output)
        }
    };

    let mut output = run_probe(use_cookies).await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !use_cookies && has_cookies && ytdlp_error_requires_cookie_retry(&stderr) {
            tracing::info!(
                "[yt-dlp probe] Unauthenticated YouTube probe failed with auth/age requirement; retrying with provided cookies"
            );
            output = run_probe(true).await?;
        } else if use_cookies && ytdlp_error_should_retry_without_cookies(&stderr) {
            tracing::info!(
                "[yt-dlp probe] Probe failed with 'The page needs to be reloaded'; retrying without cookies"
            );
            output = run_probe(false).await?;
        }
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(FluxaError::Protocol(format!("yt-dlp probe failed: {stderr}")));
    }

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    parse_ytdlp_probe_json(&stdout_str, url)
}

/// Queries `yt-dlp -J --no-playlist` to list available video/audio formats for a page URL.
pub async fn probe_ytdlp_formats(page_url: &str) -> FluxaResult<(Option<String>, Vec<MediaFormatOption>)> {
    validate_http_media_url(page_url)?;
    let bin = resolve_sidecar_binary("yt-dlp");
    let mut cmd = Command::new(bin);
    cmd.args([
        "--dump-single-json",
        "--no-warnings",
        "--no-playlist",
        "--",
        page_url,
    ]);
    configure_no_window(&mut cmd);
    let child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| FluxaError::Io(format!("Failed to execute yt-dlp: {e}")))?;
    assign_child_to_job(&child);
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| FluxaError::Io(format!("Failed to wait for yt-dlp: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(FluxaError::Protocol(format!("yt-dlp probe failed: {stderr}")));
    }

    let dump: YtDlpJsonDump = serde_json::from_slice(&output.stdout)
        .map_err(|e| FluxaError::Protocol(format!("Invalid yt-dlp JSON: {e}")))?;

    let mut options = Vec::new();
    for f in dump.formats {
        let is_audio = f.vcodec.as_deref() == Some("none") && f.acodec.as_deref() != Some("none");
        let container = f.ext.unwrap_or_else(|| "mp4".into());
        let label = format!(
            "{} ({})",
            f.resolution
                .clone()
                .or(f.format_note.clone())
                .unwrap_or_else(|| f.format_id.clone()),
            container
        );
        options.push(MediaFormatOption {
            format_id: f.format_id,
            label,
            container,
            resolution: f.resolution,
            fps: f.fps.map(|v| v as u32),
            vcodec: f.vcodec,
            acodec: f.acodec,
            filesize_approx: f.filesize.or(f.filesize_approx),
            is_audio_only: is_audio,
        });
    }

    Ok((dump.title, options))
}

/// Configures `std::process::Command` to suppress console windows on Windows.
#[inline]
pub fn configure_std_no_window(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
}

/// Terminates an entire process tree given a root PID asynchronously (never blocks Tokio worker).
pub async fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = tokio::process::Command::new("taskkill");
        cmd.args(["/F", "/T", "/PID", &pid.to_string()]);
        configure_no_window(&mut cmd);
        let _ = cmd.output().await;
    }
    #[cfg(not(windows))]
    {
        let mut cmd = tokio::process::Command::new("kill");
        cmd.args(["-9", &pid.to_string()]);
        let _ = cmd.output().await;
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct YtDlpProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub percent: Option<f64>,
}

fn parse_human_bytes(s: &str) -> Option<u64> {
    let clean = s.trim().trim_start_matches('~').trim();
    let mut num_end = 0;
    for (i, c) in clean.char_indices() {
        if c.is_ascii_digit() || c == '.' {
            num_end = i + c.len_utf8();
        } else {
            break;
        }
    }
    if num_end == 0 {
        return None;
    }
    let num: f64 = clean[..num_end].parse().ok()?;
    let unit = clean[num_end..].trim().to_ascii_lowercase();
    let multiplier: f64 = match unit.as_str() {
        "b" | "" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" | "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };
    Some((num * multiplier) as u64)
}

fn parse_human_speed(s: &str) -> u64 {
    let clean = s.trim();
    let without_s = clean.strip_suffix("/s").unwrap_or(clean);
    parse_human_bytes(without_s).unwrap_or(0)
}

fn parse_eta_secs(s: &str) -> Option<u64> {
    let clean = s.trim();
    if let Ok(v) = clean.parse::<f64>() {
        return Some(v as u64);
    }
    let parts: Vec<&str> = clean.split(':').collect();
    match parts.len() {
        2 => {
            let m: u64 = parts[0].parse().ok()?;
            let s: u64 = parts[1].parse().ok()?;
            Some(m * 60 + s)
        }
        3 => {
            let h: u64 = parts[0].parse().ok()?;
            let m: u64 = parts[1].parse().ok()?;
            let s: u64 = parts[2].parse().ok()?;
            Some(h * 3600 + m * 60 + s)
        }
        _ => None,
    }
}

pub fn parse_ytdlp_progress_line(line: &str) -> Option<YtDlpProgress> {
    let trimmed = line.trim();

    // 1. FLUXA_PROG format
    if let Some(pos) = trimmed.find("FLUXA_PROG|") {
        let rest = &trimmed[pos + 11..];
        let parts: Vec<&str> = rest.split('|').collect();
        if parts.len() >= 6 {
            let downloaded_bytes = parts[0].trim().parse::<f64>().unwrap_or(0.0) as u64;

            let total_bytes = parts[1]
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|&v| v > 0.0)
                .map(|v| v as u64)
                .or_else(|| {
                    parts[2]
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|&v| v > 0.0)
                        .map(|v| v as u64)
                });

            let speed_bps = parts[3].trim().parse::<f64>().unwrap_or(0.0) as u64;
            let eta_secs = parse_eta_secs(parts[4]);
            let percent = parts[5]
                .trim()
                .trim_end_matches('%')
                .trim()
                .parse::<f64>()
                .ok();

            return Some(YtDlpProgress {
                downloaded_bytes,
                total_bytes,
                speed_bps,
                eta_secs,
                percent,
            });
        }
    }

    // 2. Legacy fluxa: format (download:fluxa:1000:5000:200)
    if let Some(pos) = trimmed.find("fluxa:") {
        let rest = &trimmed[pos + 6..];
        let parts: Vec<&str> = rest.split(':').collect();
        if parts.len() >= 3 {
            let downloaded_bytes = parts[0].trim().parse::<f64>().unwrap_or(0.0) as u64;
            let total_bytes = parts[1]
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|&v| v > 0.0)
                .map(|v| v as u64);
            let speed_bps = parts[2].trim().parse::<f64>().unwrap_or(0.0) as u64;
            let percent = match total_bytes {
                Some(total) if total > 0 => Some((downloaded_bytes as f64 / total as f64) * 100.0),
                _ => None,
            };
            return Some(YtDlpProgress {
                downloaded_bytes,
                total_bytes,
                speed_bps,
                eta_secs: None,
                percent,
            });
        }
    }

    // 3. Standard [download] line fallback
    // e.g. "[download]  12.3% of ~ 45.20MiB at  2.34MiB/s ETA 00:15 (frag 12/120)"
    if trimmed.starts_with("[download]") {
        let content = trimmed.strip_prefix("[download]").unwrap_or(trimmed).trim();
        let mut percent = None;
        let mut total_bytes = None;
        let mut speed_bps = 0;
        let mut eta_secs = None;

        if let Some(pct_pos) = content.find('%') {
            let before_pct = content[..pct_pos].trim();
            if let Some(token) = before_pct.split_whitespace().last() {
                percent = token.parse::<f64>().ok();
            }
        }

        if let Some(of_pos) = content.find(" of ") {
            let after_of = &content[of_pos + 4..];
            let end_pos = after_of.find(" at ").unwrap_or(after_of.len());
            total_bytes = parse_human_bytes(&after_of[..end_pos]);
        }

        if let Some(at_pos) = content.find(" at ") {
            let after_at = &content[at_pos + 4..];
            let end_pos = after_at.find(" ETA ").unwrap_or(after_at.len());
            speed_bps = parse_human_speed(&after_at[..end_pos]);
        }

        if let Some(eta_pos) = content.find(" ETA ") {
            let after_eta = &content[eta_pos + 5..].trim();
            let eta_token = after_eta.split(|c: char| c.is_whitespace() || c == '(').next().unwrap_or("");
            eta_secs = parse_eta_secs(eta_token);
        }

        let downloaded_bytes = match (total_bytes, percent) {
            (Some(tot), Some(pct)) => ((tot as f64 * pct) / 100.0) as u64,
            _ => 0,
        };

        if percent.is_some() || total_bytes.is_some() || speed_bps > 0 {
            return Some(YtDlpProgress {
                downloaded_bytes,
                total_bytes,
                speed_bps,
                eta_secs,
                percent,
            });
        }
    }

    None
}

fn is_audio_only_ytdlp_download(format_id: Option<&str>, output_template: &str) -> bool {
    let tmpl_lower = output_template.trim().to_ascii_lowercase();
    if [
        ".m4a", ".mp3", ".opus", ".ogg", ".oga", ".flac", ".wav", ".aac", ".weba", ".mka",
    ]
    .iter()
    .any(|ext| tmpl_lower.ends_with(ext))
    {
        return true;
    }

    let Some(raw) = format_id else {
        return false;
    };
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty()
        || lower.contains("bv")
        || lower.contains("bestvideo")
        || lower.contains("wv")
        || lower.contains("worstvideo")
    {
        return false;
    }
    if lower.starts_with("ba")
        || lower.starts_with("bestaudio")
        || lower.starts_with("wa")
        || lower.starts_with("worstaudio")
        || lower.contains("[vcodec=none]")
        || (lower.contains("audio") && !lower.contains("video"))
    {
        return true;
    }

    let base_itag = lower.strip_suffix("-drc").unwrap_or(&lower);
    matches!(
        base_itag,
        "139"
            | "140"
            | "141"
            | "171"
            | "172"
            | "249"
            | "250"
            | "251"
            | "256"
            | "258"
            | "325"
            | "328"
            | "599"
            | "600"
            | "m4a"
            | "mp3"
            | "opus"
            | "aac"
            | "flac"
            | "ogg"
            | "wav"
    )
}

pub fn build_ytdlp_download_args(
    url: &str,
    format_id: Option<&str>,
    output_template: &str,
    cookie_file_path: Option<&Path>,
    referrer: Option<&str>,
    user_agent: Option<&str>,
    ffmpeg_location: Option<&Path>,
) -> FluxaResult<Vec<String>> {
    validate_http_media_url(url)?;
    let validated_fmt = match format_id.filter(|s| !s.trim().is_empty()) {
        Some(raw_fmt) => Some(validate_ytdlp_format_id(raw_fmt)?),
        None => None,
    };
    let audio_only = is_audio_only_ytdlp_download(validated_fmt, output_template);

    let mut args = vec![
        "--no-playlist".to_string(),
        "--no-quiet".to_string(),
        "--newline".to_string(),
        "--continue".to_string(),
        "--no-warnings".to_string(),
        "--progress".to_string(),
        "--progress-template".to_string(),
        "download:FLUXA_PROG|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s|%(progress._percent_str)s".to_string(),
        "--print".to_string(),
        "after_move:filepath".to_string(),
    ];

    if let Some(ffmpeg) = ffmpeg_location {
        args.push("--ffmpeg-location".to_string());
        args.push(ffmpeg.to_string_lossy().to_string());
        if !audio_only {
            args.push("--merge-output-format".to_string());
            args.push("mp4".to_string());
        }
    }

    if let Some(fmt) = validated_fmt {
        args.push("-f".to_string());
        if fmt.contains('+')
            || fmt.contains('/')
            || fmt.starts_with("best")
            || fmt.starts_with("ba")
            || fmt.starts_with("bv")
        {
            args.push(fmt.to_string());
        } else {
            args.push(format!("{fmt}+ba/{fmt}/best"));
        }
    } else {
        args.push("-f".to_string());
        args.push("bv*+ba/b".to_string());
    }

    if let Some(cookies_path) = cookie_file_path {
        args.push("--cookies".to_string());
        args.push(cookies_path.to_string_lossy().to_string());
    }

    if let Some(ref r) = referrer.filter(|s| !s.trim().is_empty()) {
        args.push("--referer".to_string());
        args.push(r.to_string());
    }

    if let Some(ref ua) = user_agent.filter(|s| !s.trim().is_empty()) {
        args.push("--user-agent".to_string());
        args.push(ua.to_string());
    }

    args.push("-o".to_string());
    args.push(output_template.to_string());

    args.push("--".to_string());
    args.push(url.to_string());

    Ok(args)
}

fn sanitize_cmd_args_for_logging(args: &[String]) -> String {
    let mut sanitized = Vec::new();
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            sanitized.push("[REDACTED]".to_string());
            skip_next = false;
            continue;
        }
        if arg == "--cookies" || arg == "--proxy" {
            sanitized.push(arg.clone());
            skip_next = true;
            continue;
        }
        sanitized.push(arg.clone());
    }
    sanitized.join(" ")
}

#[allow(clippy::too_many_arguments)]
#[derive(Debug, Clone, Default)]
pub struct YtDlpExtraOptions {
    pub proxy: Option<ProxyConfig>,
    pub limit_rate_bps: Option<u64>,
    pub audio_only_format: Option<String>,
    pub subtitle_langs: Option<Vec<String>>,
    pub ignore_tls_errors: bool,
}

fn format_ytdlp_proxy_arg(proxy: Option<&ProxyConfig>) -> Option<String> {
    let cfg = proxy?;
    match cfg.kind {
        fluxa_common::ProxyKind::System => None,
        fluxa_common::ProxyKind::None => Some(String::new()),
        fluxa_common::ProxyKind::Http
        | fluxa_common::ProxyKind::Https
        | fluxa_common::ProxyKind::Socks5 => {
            let raw = cfg.url.as_deref()?.trim();
            if raw.is_empty() {
                return None;
            }
            if let (Some(u), Some(p)) = (&cfg.username, &cfg.password) {
                if !u.is_empty() {
                    if let Ok(mut parsed) = Url::parse(raw) {
                        let _ = parsed.set_username(u);
                        let _ = parsed.set_password(Some(p));
                        return Some(parsed.to_string());
                    }
                }
            }
            Some(raw.to_string())
        }
    }
}

fn has_known_media_extension(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    [
        ".mp4", ".mkv", ".webm", ".mov", ".avi", ".flv", ".ts", ".m4v", ".m4a", ".mp3", ".opus",
        ".ogg", ".flac", ".wav", ".aac", ".mka",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

#[allow(clippy::too_many_arguments)]
async fn run_single_supervised_ytdlp_attempt<F1, F2, F3>(
    ytdlp_bin: &Path,
    ffmpeg_bin: Option<&Path>,
    url: &str,
    format_id: Option<&str>,
    out_template: &Path,
    cookie_path: Option<&Path>,
    referrer: Option<&str>,
    user_agent: Option<&str>,
    extra: &YtDlpExtraOptions,
    is_paused: &F1,
    is_cancelled: &F2,
    on_progress: &mut F3,
) -> FluxaResult<(u64, Option<PathBuf>)>
where
    F1: Fn() -> bool + Send + 'static,
    F2: Fn() -> bool + Send + 'static,
    F3: FnMut(YtDlpProgress) + Send,
{
    let mut cmd_args = build_ytdlp_download_args(
        url,
        format_id,
        &out_template.to_string_lossy(),
        cookie_path,
        referrer,
        user_agent,
        ffmpeg_bin,
    )?;

    // Inject optional proxy, speed limit, audio extraction, subtitle, and TLS flags before `-- <url>`
    let insert_pos = cmd_args
        .iter()
        .position(|a| a == "--")
        .unwrap_or(cmd_args.len());
    let mut extra_flags: Vec<String> = Vec::new();
    if let Some(proxy_str) = format_ytdlp_proxy_arg(extra.proxy.as_ref()) {
        extra_flags.push("--proxy".to_string());
        extra_flags.push(proxy_str);
    }
    if let Some(bps) = extra.limit_rate_bps.filter(|&v| v > 0) {
        extra_flags.push("--limit-rate".to_string());
        extra_flags.push(format!("{bps}B"));
    }
    if let Some(audio_fmt) = extra.audio_only_format.as_deref().filter(|s| !s.trim().is_empty()) {
        let clean = audio_fmt.trim();
        if clean.chars().all(|c| c.is_ascii_alphanumeric()) {
            extra_flags.push("-x".to_string());
            extra_flags.push("--audio-format".to_string());
            extra_flags.push(clean.to_string());
        }
    }
    if let Some(ref langs) = extra.subtitle_langs {
        let clean_langs: Vec<String> = langs
            .iter()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '*')))
            .collect();
        if !clean_langs.is_empty() {
            extra_flags.push("--write-subs".to_string());
            extra_flags.push("--sub-langs".to_string());
            extra_flags.push(clean_langs.join(","));
        }
    }
    if extra.ignore_tls_errors {
        extra_flags.push("--no-check-certificates".to_string());
    }
    if !extra_flags.is_empty() {
        cmd_args.splice(insert_pos..insert_pos, extra_flags);
    }

    let sanitized_args = sanitize_cmd_args_for_logging(&cmd_args);
    tracing::info!("[yt-dlp] Spawning: {} {}", ytdlp_bin.display(), sanitized_args);

    let mut cmd = Command::new(ytdlp_bin);
    cmd.args(&cmd_args);
    cmd.stdin(Stdio::null());
    cmd.env("PYTHONUNBUFFERED", "1");
    configure_no_window(&mut cmd);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| FluxaError::Io(format!("Failed to spawn yt-dlp: {e}")))?;
    assign_child_to_job(&child);

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| FluxaError::Protocol("Child stdout missing".into()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| FluxaError::Protocol("Child stderr missing".into()))?;

    let mut reader_stdout = BufReader::new(stdout).lines();
    let mut reader_stderr = BufReader::new(stderr).lines();
    let mut stdout_done = false;
    let mut stderr_done = false;
    let mut last_dl_bytes = 0u64;
    let mut captured_filepath: Option<PathBuf> = None;
    let mut last_error: Option<String> = None;
    let mut last_stderr_line: Option<String> = None;
    let mut stop_poll = tokio::time::interval(std::time::Duration::from_millis(100));
    stop_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        if is_paused() || is_cancelled() {
            if let Some(pid) = child.id() {
                kill_process_tree(pid).await;
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(FluxaError::Cancelled);
        }
        if stdout_done && stderr_done {
            break;
        }
        tokio::select! {
            biased;
            _ = stop_poll.tick() => {
                if is_paused() || is_cancelled() {
                    if let Some(pid) = child.id() {
                        kill_process_tree(pid).await;
                    }
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return Err(FluxaError::Cancelled);
                }
            }
            res = reader_stdout.next_line(), if !stdout_done => {
                match res {
                    Ok(Some(line)) => {
                        let maybe_path = process_ytdlp_stream_line(
                            false,
                            &line,
                            |p| {
                                last_dl_bytes = p.downloaded_bytes;
                                on_progress(p);
                            },
                            &mut last_error,
                        );
                        if let Some(p) = maybe_path {
                            captured_filepath = Some(p);
                        }
                    }
                    Ok(None) | Err(_) => {
                        stdout_done = true;
                    }
                }
            }
            res = reader_stderr.next_line(), if !stderr_done => {
                match res {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if !trimmed.is_empty() && !trimmed.starts_with("FLUXA_PROG|") {
                            last_stderr_line = Some(trimmed.to_string());
                        }
                        let maybe_path = process_ytdlp_stream_line(
                            true,
                            &line,
                            |p| {
                                last_dl_bytes = p.downloaded_bytes;
                                on_progress(p);
                            },
                            &mut last_error,
                        );
                        if let Some(p) = maybe_path {
                            captured_filepath = Some(p);
                        }
                    }
                    Ok(None) | Err(_) => {
                        stderr_done = true;
                    }
                }
            }
        }
    }

    let status = child.wait().await.map_err(|e| FluxaError::Io(e.to_string()))?;

    if !status.success() {
        if is_paused() || is_cancelled() {
            return Err(FluxaError::Cancelled);
        }
        let err_detail = last_error
            .or(last_stderr_line)
            .unwrap_or_else(|| "yt-dlp download failed".into());
        return Err(FluxaError::Protocol(format!("yt-dlp error: {err_detail}")));
    }

    let final_size = if let Some(ref path) = captured_filepath {
        std::fs::metadata(path).map(|m| m.len()).unwrap_or(last_dl_bytes)
    } else {
        last_dl_bytes
    };

    Ok((final_size, captured_filepath))
}

/// Runs a supervised `yt-dlp` download with live progress parsing, child process tree termination
/// on pause/cancel, smart cookie retry strategy, and final output filepath capture.
#[allow(clippy::too_many_arguments)]
pub async fn run_supervised_ytdlp_download<F1, F2, F3>(
    ytdlp_bin: &Path,
    ffmpeg_bin: Option<&Path>,
    url: &str,
    format_id: Option<&str>,
    output_dir: &Path,
    file_name: &str,
    cookies: Option<&str>,
    referrer: Option<&str>,
    user_agent: Option<&str>,
    is_paused: F1,
    is_cancelled: F2,
    on_progress: F3,
) -> FluxaResult<(u64, Option<PathBuf>)>
where
    F1: Fn() -> bool + Send + 'static,
    F2: Fn() -> bool + Send + 'static,
    F3: FnMut(YtDlpProgress) + Send,
{
    run_supervised_ytdlp_download_with_opts(
        ytdlp_bin,
        ffmpeg_bin,
        url,
        format_id,
        output_dir,
        file_name,
        cookies,
        referrer,
        user_agent,
        &YtDlpExtraOptions::default(),
        is_paused,
        is_cancelled,
        on_progress,
    )
    .await
}

/// Runs a supervised `yt-dlp` download with proxy, rate limit, subtitle, and audio-only options.
#[allow(clippy::too_many_arguments)]
pub async fn run_supervised_ytdlp_download_with_opts<F1, F2, F3>(
    ytdlp_bin: &Path,
    ffmpeg_bin: Option<&Path>,
    url: &str,
    format_id: Option<&str>,
    output_dir: &Path,
    file_name: &str,
    cookies: Option<&str>,
    referrer: Option<&str>,
    user_agent: Option<&str>,
    extra: &YtDlpExtraOptions,
    is_paused: F1,
    is_cancelled: F2,
    mut on_progress: F3,
) -> FluxaResult<(u64, Option<PathBuf>)>
where
    F1: Fn() -> bool + Send + 'static,
    F2: Fn() -> bool + Send + 'static,
    F3: FnMut(YtDlpProgress) + Send,
{
    validate_http_media_url(url)?;
    if let Some(raw_fmt) = format_id.filter(|s| !s.trim().is_empty()) {
        validate_ytdlp_format_id(raw_fmt)?;
    }

    let out_template = if file_name.is_empty()
        || file_name.eq_ignore_ascii_case("watch")
        || file_name.eq_ignore_ascii_case("download")
    {
        output_dir.join("%(title)s [%(id)s].%(ext)s")
    } else {
        // Escape `%` as `%%` so literal `%` in titles (e.g. "100% Tutorial") never triggers yt-dlp template errors
        let escaped_name = file_name.replace('%', "%%");
        if has_known_media_extension(file_name) {
            output_dir.join(escaped_name)
        } else {
            output_dir.join(format!("{escaped_name}.%(ext)s"))
        }
    };

    let has_cookies = cookies.filter(|s| !s.trim().is_empty()).is_some();
    let use_cookies = if has_cookies && should_skip_cookies_initially_for_ytdlp(url) {
        tracing::info!("[yt-dlp] YouTube URL detected; downloading without cookies initially to avoid session/reload errors");
        false
    } else {
        has_cookies
    };

    let make_cookie_guard = |with_cookies: bool| -> FluxaResult<Option<tempfile::TempPath>> {
        if with_cookies {
            if let Some(cookie_str) = cookies.filter(|s| !s.trim().is_empty()) {
                return Ok(Some(create_netscape_cookie_file(cookie_str, url)?));
            }
        }
        Ok(None)
    };

    let mut cookie_guard = make_cookie_guard(use_cookies)?;

    let mut result = run_single_supervised_ytdlp_attempt(
        ytdlp_bin,
        ffmpeg_bin,
        url,
        format_id,
        &out_template,
        cookie_guard.as_deref(),
        referrer,
        user_agent,
        extra,
        &is_paused,
        &is_cancelled,
        &mut on_progress,
    )
    .await;

    if let Err(FluxaError::Protocol(ref err_msg)) = result {
        if !use_cookies && has_cookies && ytdlp_error_requires_cookie_retry(err_msg) {
            tracing::info!(
                "[yt-dlp] Unauthenticated download encountered auth/age/members requirement; retrying with provided cookies"
            );
            cookie_guard = make_cookie_guard(true)?;
            result = run_single_supervised_ytdlp_attempt(
                ytdlp_bin,
                ffmpeg_bin,
                url,
                format_id,
                &out_template,
                cookie_guard.as_deref(),
                referrer,
                user_agent,
                extra,
                &is_paused,
                &is_cancelled,
                &mut on_progress,
            )
            .await;
        } else if use_cookies && ytdlp_error_should_retry_without_cookies(err_msg) {
            tracing::info!(
                "[yt-dlp] Download failed with 'The page needs to be reloaded'; retrying without cookies"
            );
            drop(cookie_guard);
            result = run_single_supervised_ytdlp_attempt(
                ytdlp_bin,
                ffmpeg_bin,
                url,
                format_id,
                &out_template,
                None,
                referrer,
                user_agent,
                extra,
                &is_paused,
                &is_cancelled,
                &mut on_progress,
            )
            .await;
        }
    }

    result
}

/// Executes a `yt-dlp` download job, parsing structured progress lines.
pub async fn run_ytdlp_download<F>(
    page_url: &str,
    format_id: Option<&str>,
    audio_only_format: Option<&str>,
    output_path: &Path,
    mut on_progress: F,
) -> FluxaResult<()>
where
    F: FnMut(u64, Option<u64>, u64) + Send,
{
    validate_http_media_url(page_url)?;
    let bin = resolve_sidecar_binary("yt-dlp");
    let mut cmd = Command::new(bin);
    cmd.args([
        "--newline",
        "--no-warnings",
        "--progress-template",
        "download:fluxa:%(progress.downloaded_bytes)s:%(progress.total_bytes)s:%(progress.speed)s",
        "-o",
        &output_path.to_string_lossy(),
    ]);

    if let Some(audio_fmt) = audio_only_format {
        let safe_audio = validate_ytdlp_format_id(audio_fmt)?;
        cmd.args(["-x", "--audio-format", safe_audio]);
    } else if let Some(fmt) = format_id {
        let safe_fmt = validate_ytdlp_format_id(fmt)?;
        cmd.args(["-f", safe_fmt]);
    }

    cmd.arg("--").arg(page_url);
    configure_no_window(&mut cmd);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| FluxaError::Io(format!("Failed to spawn yt-dlp: {e}")))?;
    assign_child_to_job(&child);

    if let Some(stdout) = child.stdout.take() {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(rest) = line.trim().strip_prefix("fluxa:") {
                let parts: Vec<&str> = rest.split(':').collect();
                if parts.len() >= 3 {
                    let dl = parts[0].parse::<f64>().unwrap_or(0.0) as u64;
                    let total = parts[1].parse::<f64>().ok().map(|v| v as u64);
                    let speed = parts[2].parse::<f64>().unwrap_or(0.0) as u64;
                    on_progress(dl, total, speed);
                }
            }
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| FluxaError::Io(e.to_string()))?;
    if !status.success() {
        return Err(FluxaError::Protocol("yt-dlp exited with non-zero status".into()));
    }
    Ok(())
}

/// Verifies a downloaded `yt-dlp.exe` binary against an official `SHA2-256SUMS` manifest
/// before installing it (Blueprint §11: "yt-dlp updates verify the checksum from the official release").
pub fn verify_ytdlp_release_bytes(binary_bytes: &[u8], sha256sums_text: &str) -> FluxaResult<String> {
    let expected = fluxa_engine::parse_sha256_sidefile(sha256sums_text, Some("yt-dlp.exe"))
        .ok_or_else(|| {
            FluxaError::SecurityViolation("yt-dlp.exe entry missing in SHA2-256SUMS".into())
        })?;

    let mut hasher = Sha256::new();
    hasher.update(binary_bytes);
    let actual = hex::encode(hasher.finalize());

    if actual != expected {
        return Err(FluxaError::ChecksumMismatch {
            algo: "sha256".into(),
            expected,
            actual,
        });
    }
    Ok(actual)
}

pub fn process_ytdlp_stream_line<F>(
    is_stderr: bool,
    line: &str,
    mut on_progress: F,
    last_error: &mut Option<String>,
) -> Option<PathBuf>
where
    F: FnMut(YtDlpProgress),
{
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(prog) = parse_ytdlp_progress_line(trimmed) {
        on_progress(prog);
        return None;
    }

    if is_stderr {
        tracing::warn!("[yt-dlp stderr] {trimmed}");
        if trimmed.starts_with("ERROR:") || trimmed.contains("ERROR") {
            *last_error = Some(trimmed.to_string());
        }
        None
    } else {
        if !trimmed.starts_with('[') && !trimmed.starts_with("download:") {
            let p = PathBuf::from(trimmed);
            if p.is_file() || p.parent().map(|dir| dir.exists()).unwrap_or(false) {
                return Some(p);
            }
        }
        None
    }
}

/// Determines if yt-dlp should initially skip cookies for a given URL (e.g. YouTube).
pub fn should_skip_cookies_initially_for_ytdlp(url: &str) -> bool {
    if let Ok(parsed) = url::Url::parse(url) {
        if let Some(host) = parsed.host_str().map(|h| h.to_lowercase()) {
            return host == "youtu.be"
                || host.ends_with(".youtu.be")
                || host == "youtube.com"
                || host.ends_with(".youtube.com");
        }
    }
    let lower = url.to_lowercase();
    lower.contains("youtube.com/") || lower.contains("youtu.be/")
}

/// Checks if an error from an unauthenticated yt-dlp run indicates authentication,
/// age restriction, or membership requirements that warrant retrying with cookies.
pub fn ytdlp_error_requires_cookie_retry(stderr: &str) -> bool {
    let lower = stderr.to_lowercase();
    lower.contains("sign in to confirm")
        || lower.contains("login required")
        || lower.contains("members-only")
        || lower.contains("private video")
        || lower.contains("confirm your age")
        || lower.contains("age-restricted")
        || lower.contains("requires authentication")
        || (lower.contains("age") && (lower.contains("verify") || lower.contains("confirm") || lower.contains("restricted") || lower.contains("sign in")))
        || lower.contains("--cookies")
        || (lower.contains("cookies") && (lower.contains("pass") || lower.contains("export") || lower.contains("need") || lower.contains("use")))
}

/// Checks if an error from a yt-dlp run indicates a session / PO-token invalidation
/// (e.g. "The page needs to be reloaded.") that warrants retrying without cookies.
pub fn ytdlp_error_should_retry_without_cookies(stderr: &str) -> bool {
    let lower = stderr.to_lowercase();
    lower.contains("the page needs to be reloaded")
        || lower.contains("page needs to be reloaded")
}

#[cfg(test)]
mod tests {
    use super::*;
    use cipher::BlockEncrypt;
    use fluxa_testserver::TestServerHandle;

    #[test]
    fn aes128_cbc_roundtrip_with_pkcs7_padding() {
        let key = *b"0123456789abcdef";
        let iv = *b"fedcba9876543210";
        let plaintext = b"Fluxa HLS segment payload with arbitrary length!";
        let pad_len = 16 - (plaintext.len() % 16);
        let mut padded = plaintext.to_vec();
        padded.extend(std::iter::repeat_n(pad_len as u8, pad_len));

        let cipher = Aes128::new((&key).into());
        let mut encrypted = padded.clone();
        let mut prev = iv;
        for block in encrypted.as_chunks_mut::<16>().0 {
            for (b, p) in block.iter_mut().zip(prev.iter()) {
                *b ^= *p;
            }
            let ga = cipher::generic_array::GenericArray::from_mut_slice(block);
            cipher.encrypt_block(ga);
            prev.copy_from_slice(block);
        }

        let decrypted = decrypt_aes128_cbc_segment(&encrypted, &key, &iv).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[tokio::test]
    async fn hls_master_and_variant_download_from_harness() {
        let srv = TestServerHandle::start().await;
        let dir = tempfile::tempdir().unwrap();
        let out_file = dir.path().join("video.ts");
        let no_proxy = ProxyConfig::none();

        let total = download_hls_stream(
            &srv.url("/hls/master.m3u8"),
            Some("1080p"),
            &BTreeMap::new(),
            None,
            Some(&no_proxy),
            &out_file,
            &HierarchicalLimiter::default(),
            || false,
            || false,
            |_, _, _| {},
        )
        .await
        .unwrap();

        assert_eq!(total, 3 * 1024);
        assert_eq!(std::fs::metadata(&out_file).unwrap().len(), 3 * 1024);
    }

    #[tokio::test]
    async fn test_hls_pause_and_resume_preserves_bytes() {
        let srv = TestServerHandle::start().await;
        let dir = tempfile::tempdir().unwrap();
        let out_file = dir.path().join("hls_pause_test.ts");
        let no_proxy = ProxyConfig::none();

        let pause_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pf = pause_flag.clone();

        // 1. Run until 1st segment finishes, then pause
        let res = download_hls_stream(
            &srv.url("/hls/master.m3u8"),
            Some("1080p"),
            &BTreeMap::new(),
            None,
            Some(&no_proxy),
            &out_file,
            &HierarchicalLimiter::default(),
            move || pf.load(std::sync::atomic::Ordering::SeqCst),
            || false,
            {
                let pf2 = pause_flag.clone();
                move |_bytes, done_segs, _total| {
                    if done_segs >= 1 {
                        pf2.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            },
        )
        .await;

        assert!(matches!(res, Err(FluxaError::Cancelled)));

        // 2. Resume download to completion
        let total = download_hls_stream(
            &srv.url("/hls/master.m3u8"),
            Some("1080p"),
            &BTreeMap::new(),
            None,
            Some(&no_proxy),
            &out_file,
            &HierarchicalLimiter::default(),
            || false,
            || false,
            |_, _, _| {},
        )
        .await
        .unwrap();

        assert_eq!(total, 3 * 1024);
        assert_eq!(std::fs::metadata(&out_file).unwrap().len(), 3 * 1024);
    }

    #[tokio::test]
    async fn test_dash_manifest_and_download_offline() {
        let srv = TestServerHandle::start().await;
        let dir = tempfile::tempdir().unwrap();
        let out_file = dir.path().join("dash_test.mp4");
        let no_proxy = ProxyConfig::none();

        let total = download_dash_stream(
            &srv.url("/dash/manifest.mpd"),
            Some("video_1080p"),
            &BTreeMap::new(),
            None,
            Some(&no_proxy),
            &out_file,
            &HierarchicalLimiter::default(),
            || false,
            || false,
            |_, _, _| {},
        )
        .await
        .unwrap();

        assert!(total > 0);
        assert!(out_file.exists());
    }

    #[tokio::test]
    async fn test_dash_pause_and_resume_preserves_bytes() {
        let srv = TestServerHandle::start().await;
        let dir = tempfile::tempdir().unwrap();
        let out_file = dir.path().join("dash_pause_test.mp4");
        let no_proxy = ProxyConfig::none();

        let pause_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pf = pause_flag.clone();

        // 1. Run until 1st media segment finishes, then pause
        let res = download_dash_stream(
            &srv.url("/dash/manifest.mpd"),
            Some("video_1080p"),
            &BTreeMap::new(),
            None,
            Some(&no_proxy),
            &out_file,
            &HierarchicalLimiter::default(),
            move || pf.load(std::sync::atomic::Ordering::SeqCst),
            || false,
            {
                let pf2 = pause_flag.clone();
                move |_bytes, done_segs, _total| {
                    if done_segs >= 1 {
                        pf2.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            },
        )
        .await;

        assert!(matches!(res, Err(FluxaError::Cancelled)));

        // 2. Resume download to completion
        let total = download_dash_stream(
            &srv.url("/dash/manifest.mpd"),
            Some("video_1080p"),
            &BTreeMap::new(),
            None,
            Some(&no_proxy),
            &out_file,
            &HierarchicalLimiter::default(),
            || false,
            || false,
            |_, _, _| {},
        )
        .await
        .unwrap();

        assert!(total > 0);
        assert!(out_file.exists());
    }

    #[test]
    fn dash_mpd_parser_extracts_representations() {
        let mpd = r#"<?xml version="1.0"?>
        <MPD xmlns="urn:mpeg:dash:schema:mpd:2011">
          <Period>
            <AdaptationSet mimeType="video/mp4">
              <Representation id="v1080" bandwidth="4200000" width="1920" height="1080" codecs="avc1.640028"/>
              <Representation id="v720" bandwidth="1800000" width="1280" height="720" codecs="avc1.4d401f"/>
            </AdaptationSet>
          </Period>
        </MPD>"#;
        let formats = parse_dash_mpd_formats(mpd).unwrap();
        assert_eq!(formats.len(), 2);
        assert_eq!(formats[0].resolution.as_deref(), Some("1920x1080"));
    }

    #[test]
    fn sidecar_locator_respects_priority_order() {
        let temp_dir = tempfile::tempdir().unwrap();
        let custom_bin = temp_dir.path().join("my-custom-ytdlp.exe");
        std::fs::write(&custom_bin, b"mock binary").unwrap();

        let data_dir = temp_dir.path().join("data");
        let bin_dir = data_dir.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let data_bin = bin_dir.join(if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" });
        std::fs::write(&data_bin, b"data binary").unwrap();

        // Priority 1: User-configured path
        let resolved = resolve_sidecar("yt-dlp", Some(&custom_bin.to_string_lossy()), &data_dir);
        assert_eq!(resolved, Some(custom_bin.clone()));

        // Priority 2: In data_dir/bin/
        let resolved2 = resolve_sidecar("yt-dlp", None, &data_dir);
        assert_eq!(resolved2, Some(data_bin));
    }

    #[test]
    fn netscape_cookie_tempfile_created_and_cleaned_up() {
        let cookie_str = "SID=abc123xyz; HSID=def456uvw";
        let cookie_guard = create_netscape_cookie_file(cookie_str, "https://www.youtube.com/watch?v=123").unwrap();
        let path = cookie_guard.to_path_buf();
        assert!(path.exists());
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains(".youtube.com"));
        assert!(content.contains("SID\tabc123xyz"));
        assert!(content.contains("HSID\tdef456uvw"));

        // Dropping guard removes file
        drop(cookie_guard);
        assert!(!path.exists());
    }

    #[test]
    fn parse_ytdlp_probe_json_extracts_and_sorts_formats() {
        let sample_json = r#"{
            "title": "Big Buck Bunny 4K",
            "uploader": "Blender Foundation",
            "duration": 596,
            "thumbnail": "https://example.com/thumb.jpg",
            "webpage_url": "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            "formats": [
                {
                    "format_id": "140",
                    "ext": "m4a",
                    "vcodec": "none",
                    "acodec": "mp4a.40.2",
                    "abr": 128.0,
                    "filesize": 9500000,
                    "resolution": "audio only"
                },
                {
                    "format_id": "251",
                    "ext": "webm",
                    "vcodec": "none",
                    "acodec": "opus",
                    "abr": 160.0,
                    "filesize": 11000000,
                    "resolution": "audio only"
                },
                {
                    "format_id": "18",
                    "ext": "mp4",
                    "vcodec": "avc1.42001E",
                    "acodec": "mp4a.40.2",
                    "height": 360,
                    "width": 640,
                    "fps": 30.0,
                    "filesize": 25000000,
                    "resolution": "640x360"
                },
                {
                    "format_id": "137",
                    "ext": "mp4",
                    "vcodec": "avc1.640028",
                    "acodec": "none",
                    "height": 1080,
                    "width": 1920,
                    "fps": 60.0,
                    "filesize": 120000000,
                    "resolution": "1920x1080"
                },
                {
                    "format_id": "313",
                    "ext": "webm",
                    "vcodec": "vp9",
                    "acodec": "none",
                    "height": 2160,
                    "width": 3840,
                    "fps": 60.0,
                    "filesize": 450000000,
                    "resolution": "3840x2160"
                }
            ]
        }"#;

        let result = parse_ytdlp_probe_json(sample_json, "https://www.youtube.com/watch?v=aqz-KE-bpKQ").unwrap();
        assert_eq!(result.title, "Big Buck Bunny 4K");
        assert_eq!(result.duration_secs, Some(596));
        assert_eq!(result.thumbnail_url.as_deref(), Some("https://example.com/thumb.jpg"));

        // Video formats should be sorted 2160p down to 360p, then audio-only formats
        assert_eq!(result.formats[0].format_id, "313");
        assert_eq!(result.formats[0].resolution.as_deref(), Some("3840x2160"));
        assert!(result.formats[0].needs_ffmpeg_merge); // video-only DASH stream needs merge

        assert_eq!(result.formats[1].format_id, "137");
        assert_eq!(result.formats[1].fps, Some(60));
        assert!(result.formats[1].needs_ffmpeg_merge);

        // Pre-merged format 18 has both vcodec and acodec
        let f18 = result.formats.iter().find(|f| f.format_id == "18").unwrap();
        assert!(!f18.needs_ffmpeg_merge);
        assert!(!f18.is_audio_only);

        // Audio-only formats
        let audio_formats: Vec<_> = result.formats.iter().filter(|f| f.is_audio_only).collect();
        assert_eq!(audio_formats.len(), 2);
        assert!(!audio_formats[0].needs_ffmpeg_merge);
    }

    #[test]
    fn test_ytdlp_download_args_and_progress_parser() {
        let args = build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ&list=RD123&start_radio=1",
            Some("137"),
            "C:\\Downloads\\%(title)s.%(ext)s",
            None,
            None,
            None,
            Some(Path::new("C:\\bin\\ffmpeg.exe")),
        )
        .unwrap();

        assert!(args.contains(&"--no-playlist".to_string()));
        assert!(args.contains(&"--no-quiet".to_string()));
        assert!(args.contains(&"--newline".to_string()));
        assert!(args.contains(&"--progress".to_string()));
        assert!(args.iter().any(|a| a.contains("FLUXA_PROG|")));

        // Parse FLUXA_PROG line with NA total_bytes, float speed, and estimate fallback
        let prog_line = "download:FLUXA_PROG|10485760|NA|52428800|2097152.5|20| 20.0%";
        let p1 = parse_ytdlp_progress_line(prog_line).expect("Must parse FLUXA_PROG line");
        assert_eq!(p1.downloaded_bytes, 10485760);
        assert_eq!(p1.total_bytes, Some(52428800));
        assert_eq!(p1.speed_bps, 2097152);
        assert_eq!(p1.eta_secs, Some(20));

        // Parse standard [download] line with ~ estimate and fragments
        let standard_line = "[download]  12.3% of ~ 45.20MiB at  2.34MiB/s ETA 00:15 (frag 12/120)";
        let p2 = parse_ytdlp_progress_line(standard_line).expect("Must parse standard [download] line");
        assert_eq!(p2.percent, Some(12.3));
        assert!(p2.total_bytes.unwrap() > 40_000_000);
        assert!(p2.downloaded_bytes > 5_000_000);
        assert!(p2.speed_bps > 2_000_000);
        assert_eq!(p2.eta_secs, Some(15));
    }

    #[test]
    fn test_ytdlp_smart_cookie_strategy_heuristics() {
        // 1. should_skip_cookies_initially_for_ytdlp
        assert!(should_skip_cookies_initially_for_ytdlp("https://www.youtube.com/watch?v=MMQJ-HjDeL0"));
        assert!(should_skip_cookies_initially_for_ytdlp("https://youtu.be/abc"));
        assert!(should_skip_cookies_initially_for_ytdlp("https://music.youtube.com/watch?v=123"));
        assert!(!should_skip_cookies_initially_for_ytdlp("https://vimeo.com/123456"));
        assert!(!should_skip_cookies_initially_for_ytdlp("https://example.com/video.mp4"));

        // 2. ytdlp_error_requires_cookie_retry
        assert!(ytdlp_error_requires_cookie_retry("ERROR: [youtube] xyz: Sign in to confirm your age"));
        assert!(ytdlp_error_requires_cookie_retry("ERROR: [youtube] xyz: Login required"));
        assert!(ytdlp_error_requires_cookie_retry("ERROR: [youtube] xyz: This video is only available to channel members-only"));
        assert!(ytdlp_error_requires_cookie_retry("ERROR: [youtube] xyz: Private video. Sign in to view"));
        assert!(!ytdlp_error_requires_cookie_retry("ERROR: [youtube] Unable to download webpage: HTTP Error 404: Not Found"));
        assert!(!ytdlp_error_requires_cookie_retry("ERROR: Connection refused"));

        // 3. ytdlp_error_should_retry_without_cookies
        assert!(ytdlp_error_should_retry_without_cookies("ERROR: [youtube] YzT9U2PZaUI: The page needs to be reloaded."));
        assert!(!ytdlp_error_should_retry_without_cookies("ERROR: [youtube] xyz: Sign in to confirm your age"));
        assert!(!ytdlp_error_should_retry_without_cookies("ERROR: [generic] HTTP Error 503: Service Unavailable"));
    }

    #[test]
    fn test_ytdlp_stderr_progress_parsed_and_not_error() {
        let stderr_prog_line = "download:FLUXA_PROG|10485760|52428800|NA|2097152|20| 20.0%";
        let mut progress_received = None;
        let mut last_error = None;

        let res = process_ytdlp_stream_line(
            true, // is_stderr
            stderr_prog_line,
            |p| progress_received = Some(p),
            &mut last_error,
        );

        assert!(res.is_none());
        assert!(last_error.is_none(), "Progress line on stderr must not be treated as an error");
        let p = progress_received.expect("Progress on stderr must be parsed and delivered to callback");
        assert_eq!(p.downloaded_bytes, 10485760);
        assert_eq!(p.total_bytes, Some(52428800));
        assert_eq!(p.speed_bps, 2097152);
    }

    #[tokio::test]
    async fn ytdlp_rejects_leading_dash_urls_and_invalid_format_ids_and_includes_double_dash() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = AppSettings::default();

        // 1. probe_media_url rejects leading-dash CLI flag injection strings
        let err_exec = probe_media_url(
            "--exec=calc.exe",
            None,
            None,
            None,
            &settings,
            tmp.path(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err_exec, FluxaError::InvalidUrl(_)));

        let err_file = probe_media_url(
            "file:///C:/Windows/win.ini",
            None,
            None,
            None,
            &settings,
            tmp.path(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err_file, FluxaError::InvalidUrl(_)));

        // 2. build_ytdlp_download_args rejects leading-dash URLs and invalid format_ids
        assert!(build_ytdlp_download_args(
            "--config-locations=/tmp/evil",
            Some("137"),
            "out.mp4",
            None,
            None,
            None,
            None,
        )
        .is_err());

        assert!(build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            Some("--exec=calc"),
            "out.mp4",
            None,
            None,
            None,
            None,
        )
        .is_err());

        assert!(build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            Some("137;calc"),
            "out.mp4",
            None,
            None,
            None,
            None,
        )
        .is_err());

        // 3. Valid call always places "--" immediately before the positional URL
        let args = build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            Some("137+140"),
            "out.mp4",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let len = args.len();
        assert!(len >= 2);
        assert_eq!(args[len - 2], "--");
        assert_eq!(args[len - 1], "https://www.youtube.com/watch?v=aqz-KE-bpKQ");
    }

    #[test]
    fn test_r2_ytdlp_audio_only_selector_and_real_world_format_ids() {
        // 1. Audio-only itag 140 produces 140+ba/140/best (NOT 140+ba/best/140) and omits --merge-output-format mp4
        let audio_args = build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            Some("140"),
            "C:\\Downloads\\%(title)s.%(ext)s",
            None,
            None,
            None,
            Some(Path::new("C:\\bin\\ffmpeg.exe")),
        )
        .unwrap();
        let f_idx = audio_args.iter().position(|a| a == "-f").expect("-f flag");
        assert_eq!(audio_args[f_idx + 1], "140+ba/140/best");
        assert!(audio_args.contains(&"--ffmpeg-location".to_string()));
        assert!(
            !audio_args.contains(&"--merge-output-format".to_string()),
            "audio-only format must NOT force --merge-output-format mp4: {audio_args:?}"
        );

        // Audio-only itag 251 or .m4a output template also omits --merge-output-format mp4
        let opus_args = build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            Some("251"),
            "C:\\Downloads\\song.webm",
            None,
            None,
            None,
            Some(Path::new("C:\\bin\\ffmpeg.exe")),
        )
        .unwrap();
        let f251_idx = opus_args.iter().position(|a| a == "-f").unwrap();
        assert_eq!(opus_args[f251_idx + 1], "251+ba/251/best");
        assert!(!opus_args.contains(&"--merge-output-format".to_string()));

        // Video DASH format 137 keeps --merge-output-format mp4 and uses 137+ba/137/best
        let video_args = build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            Some("137"),
            "C:\\Downloads\\%(title)s.%(ext)s",
            None,
            None,
            None,
            Some(Path::new("C:\\bin\\ffmpeg.exe")),
        )
        .unwrap();
        let f137_idx = video_args.iter().position(|a| a == "-f").unwrap();
        assert_eq!(video_args[f137_idx + 1], "137+ba/137/best");
        assert!(video_args.contains(&"--merge-output-format".to_string()));

        // 2. Real-world yt-dlp selectors with *, :, [, ], (, ), and spaces are accepted
        let bva_args = build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            Some("bv*+ba/b"),
            "out.mp4",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let fbva_idx = bva_args.iter().position(|a| a == "-f").unwrap();
        assert_eq!(bva_args[fbva_idx + 1], "bv*+ba/b");

        let twitch_args = build_ytdlp_download_args(
            "https://www.twitch.tv/videos/123456",
            Some("720p60 (source)"),
            "stream.mp4",
            None,
            None,
            None,
            Some(Path::new("C:\\bin\\ffmpeg.exe")),
        )
        .unwrap();
        let ftw_idx = twitch_args.iter().position(|a| a == "-f").unwrap();
        assert_eq!(
            twitch_args[ftw_idx + 1],
            "720p60 (source)+ba/720p60 (source)/best"
        );

        let filter_args = build_ytdlp_download_args(
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            Some("bestvideo[height<=1080][ext=mp4]+bestaudio[ext=m4a]/best"),
            "filtered.mp4",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(filter_args.iter().any(|a| a.contains("[height<=1080]")));

        // 3. Control chars, empty strings, leading '-', and >128 chars are rejected
        assert!(validate_ytdlp_format_id("").is_err());
        assert!(validate_ytdlp_format_id("-f").is_err());
        assert!(validate_ytdlp_format_id("140\n--exec=calc").is_err());
        assert!(validate_ytdlp_format_id("140\x7f").is_err());
        assert!(validate_ytdlp_format_id(&"a".repeat(129)).is_err());
    }
}
