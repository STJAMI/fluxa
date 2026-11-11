//! HLS (`.m3u8`), DASH (`.mpd`), `yt-dlp`, and `ffmpeg` media subsystem.
//! Blueprint §4.5 & Phase 5.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use aes::Aes128;
use cipher::{BlockDecrypt, KeyInit};
use fluxa_common::{FluxaError, FluxaResult, MediaFormatOption};
use fluxa_engine::HierarchicalLimiter;
use serde::Deserialize;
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedHlsManifest {
    Master(Vec<HlsVariant>),
    Media(HlsMediaPlaylist),
}

/// Parses an HLS `.m3u8` manifest (master or media playlist) and resolves relative URLs against `base_url`.
pub fn parse_hls_manifest(base_url: &str, text: &str) -> FluxaResult<ParsedHlsManifest> {
    let base = Url::parse(base_url).map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;
    let lines: Vec<&str> = text.lines().map(|l| l.trim()).collect();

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
        variants.sort_by(|a, b| b.bandwidth.cmp(&a.bandwidth));
        return Ok(ParsedHlsManifest::Master(variants));
    }

    let mut init_map_uri = None;
    let mut key = None;
    let mut media_sequence = 0u64;
    let mut segments = Vec::new();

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
            if method.eq_ignore_ascii_case("AES-128") {
                if let Some(u) = extract_m3u8_attr(key_attrs, "URI") {
                    let iv = extract_m3u8_attr(key_attrs, "IV").and_then(|iv_s| {
                        let clean = iv_s.trim_start_matches("0x").trim_start_matches("0X");
                        let bytes = hex::decode(clean).ok()?;
                        bytes.try_into().ok()
                    });
                    key = Some(HlsEncryptionKey {
                        uri: resolve_url(&base, &u)?,
                        iv,
                    });
                }
            }
        } else if !line.starts_with('#') {
            segments.push(resolve_url(&base, line)?);
        }
    }

    Ok(ParsedHlsManifest::Media(HlsMediaPlaylist {
        init_map_uri,
        key,
        media_sequence,
        segments,
    }))
}

fn resolve_url(base: &Url, rel: &str) -> FluxaResult<String> {
    base.join(rel)
        .map(|u| u.to_string())
        .map_err(|e| FluxaError::InvalidUrl(e.to_string()))
}

fn extract_m3u8_attr(attrs: &str, key: &str) -> Option<String> {
    for part in attrs.split(',') {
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
    if ciphertext.is_empty() || ciphertext.len() % 16 != 0 {
        return Err(FluxaError::Protocol(
            "AES-128-CBC segment length must be a non-zero multiple of 16".into(),
        ));
    }

    let cipher = Aes128::new(key.into());
    let mut out = ciphertext.to_vec();
    let mut prev_block = *iv;

    for chunk in out.chunks_exact_mut(16) {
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

/// Downloads an HLS stream (handling master playlist selection and AES-128 decryption)
/// and writes/muxes the output file.
pub async fn download_hls_stream<F>(
    manifest_url: &str,
    preferred_variant_id: Option<&str>,
    headers: &BTreeMap<String, String>,
    output_path: &Path,
    limiter: &HierarchicalLimiter,
    mut on_progress: F,
) -> FluxaResult<u64>
where
    F: FnMut(u64, usize, usize) + Send,
{
    let mut hdr_map = reqwest::header::HeaderMap::new();
    for (k, v) in headers {
        if let (Ok(n), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(k.as_bytes()),
            reqwest::header::HeaderValue::from_str(v),
        ) {
            hdr_map.insert(n, val);
        }
    }
    let client = reqwest::Client::builder()
        .default_headers(hdr_map)
        .no_proxy()
        .build()
        .map_err(|e| FluxaError::Network(e.to_string()))?;

    let initial_text = client
        .get(manifest_url)
        .send()
        .await
        .map_err(|e| FluxaError::Network(e.to_string()))?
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

            let sub_text = client
                .get(&chosen.uri)
                .send()
                .await
                .map_err(|e| FluxaError::Network(e.to_string()))?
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

    let aes_key: Option<([u8; 16], Option<[u8; 16]>)> = if let Some(ref k) = playlist.key {
        let key_bytes = client
            .get(&k.uri)
            .send()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?
            .bytes()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?;
        let arr: [u8; 16] = key_bytes
            .as_ref()
            .try_into()
            .map_err(|_| FluxaError::Protocol("HLS AES-128 key must be 16 bytes".into()))?;
        Some((arr, k.iv))
    } else {
        None
    };

    let ts_temp = output_path.with_extension("fluxa-hls.ts");
    if let Some(parent) = ts_temp.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out_file = File::create(&ts_temp)?;
    let mut total_bytes = 0u64;

    if let Some(ref init_uri) = playlist.init_map_uri {
        let init_bytes = client
            .get(init_uri)
            .send()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?
            .bytes()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?;
        limiter.acquire(init_bytes.len()).await;
        out_file.write_all(&init_bytes)?;
        total_bytes += init_bytes.len() as u64;
    }

    let total_segs = playlist.segments.len();
    for (idx, seg_url) in playlist.segments.iter().enumerate() {
        let raw = client
            .get(seg_url)
            .send()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?
            .bytes()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?;
        limiter.acquire(raw.len()).await;

        let payload = if let Some((ref key_arr, ref explicit_iv)) = aes_key {
            let iv = explicit_iv.unwrap_or_else(|| {
                let seq = playlist.media_sequence + idx as u64;
                let mut iv_bytes = [0u8; 16];
                iv_bytes[8..16].copy_from_slice(&seq.to_be_bytes());
                iv_bytes
            });
            decrypt_aes128_cbc_segment(&raw, key_arr, &iv)?
        } else {
            raw.to_vec()
        };

        out_file.write_all(&payload)?;
        total_bytes += payload.len() as u64;
        on_progress(total_bytes, idx + 1, total_segs);
    }
    out_file.flush()?;
    drop(out_file);

    // If output extension is .mp4 or .mkv and ffmpeg is available, remux with `-c copy`;
    // otherwise move the assembled stream directly.
    let ext = output_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("ts")
        .to_ascii_lowercase();
    if (ext == "mp4" || ext == "mkv") && mux_with_ffmpeg(&ts_temp, output_path).await.is_ok() {
        let _ = std::fs::remove_file(&ts_temp);
    } else {
        if output_path.exists() {
            let _ = std::fs::remove_file(output_path);
        }
        std::fs::rename(&ts_temp, output_path)?;
    }

    Ok(total_bytes)
}

/// Remuxes an input media stream into `output_path` using `ffmpeg -y -i <in> -c copy <out>`.
pub async fn mux_with_ffmpeg(input_path: &Path, output_path: &Path) -> FluxaResult<()> {
    let ffmpeg_bin = resolve_sidecar_binary("ffmpeg");
    let status = Command::new(ffmpeg_bin)
        .args([
            "-y",
            "-loglevel",
            "error",
            "-i",
            &input_path.to_string_lossy(),
            "-c",
            "copy",
            &output_path.to_string_lossy(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .await
        .map_err(|e| FluxaError::Io(format!("Failed to invoke ffmpeg: {e}")))?;

    if !status.success() {
        return Err(FluxaError::Protocol("ffmpeg mux exited with error".into()));
    }
    Ok(())
}

/// Resolves a sidecar binary (`yt-dlp`, `ffmpeg`, `7z`) from the app's `binaries/` folder or system `PATH`.
pub fn resolve_sidecar_binary(name: &str) -> PathBuf {
    let exe_name = if cfg!(windows) && !name.ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_string()
    };

    if let Ok(cur_exe) = std::env::current_exe() {
        if let Some(dir) = cur_exe.parent() {
            let candidate = dir.join(&exe_name);
            if candidate.exists() {
                return candidate;
            }
            let sub = dir.join("binaries").join(&exe_name);
            if sub.exists() {
                return sub;
            }
        }
    }
    PathBuf::from(exe_name)
}

#[derive(Debug, Deserialize)]
struct YtDlpJsonDump {
    #[allow(dead_code)]
    pub title: Option<String>,
    #[serde(default)]
    pub formats: Vec<YtDlpFormatEntry>,
}

#[derive(Debug, Deserialize)]
struct YtDlpFormatEntry {
    pub format_id: String,
    pub ext: Option<String>,
    pub resolution: Option<String>,
    pub fps: Option<f64>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub filesize: Option<u64>,
    pub filesize_approx: Option<u64>,
    pub format_note: Option<String>,
}

/// Queries `yt-dlp -J --no-playlist` to list available video/audio formats for a page URL.
pub async fn probe_ytdlp_formats(page_url: &str) -> FluxaResult<(Option<String>, Vec<MediaFormatOption>)> {
    let bin = resolve_sidecar_binary("yt-dlp");
    let output = Command::new(bin)
        .args([
            "--dump-single-json",
            "--no-warnings",
            "--no-playlist",
            page_url,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| FluxaError::Io(format!("Failed to execute yt-dlp: {e}")))?;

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
        cmd.args(["-x", "--audio-format", audio_fmt]);
    } else if let Some(fmt) = format_id {
        cmd.args(["-f", fmt]);
    }

    cmd.arg(page_url);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| FluxaError::Io(format!("Failed to spawn yt-dlp: {e}")))?;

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
        padded.extend(std::iter::repeat(pad_len as u8).take(pad_len));

        let cipher = Aes128::new((&key).into());
        let mut encrypted = padded.clone();
        let mut prev = iv;
        for block in encrypted.chunks_exact_mut(16) {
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

        let total = download_hls_stream(
            &srv.url("/hls/master.m3u8"),
            Some("1080p"),
            &BTreeMap::new(),
            &out_file,
            &HierarchicalLimiter::default(),
            |_, _, _| {},
        )
        .await
        .unwrap();

        assert_eq!(total, 3 * 1024);
        assert_eq!(std::fs::metadata(&out_file).unwrap().len(), 3 * 1024);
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
}
