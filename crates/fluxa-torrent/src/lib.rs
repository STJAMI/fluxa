//! Embedded BitTorrent & Magnet subsystem (`.torrent` Bencode parser, SHA-1 info_hash,
//! Magnet URI parser, file selection, sequential piece scheduling, seeding limits,
//! and BEP-19 WebSeed / peer piece assembly).
//! Blueprint §4.6 & Phase 6.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;

use fluxa_common::{FluxaError, FluxaResult, ProxyConfig, TorrentFileEntry};
use fluxa_engine::{build_http_client, HttpClientOptions};
use librqbit::api::TorrentIdOrHash;
use librqbit::{AddTorrent, AddTorrentOptions, ManagedTorrent, Session, SessionOptions};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use url::Url;

pub type ManagedTorrentHandle = Arc<ManagedTorrent>;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TorrentLiveStats {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
    pub upload_speed_bps: u64,
    pub peers: u32,
    pub finished: bool,
    pub file_progress: Vec<u64>,
    #[serde(default)]
    pub resolved_name: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct TorrentSessionManager {
    default_output_dir: PathBuf,
    session: Arc<RwLock<Option<Arc<Session>>>>,
    active_handles: Arc<RwLock<BTreeMap<String, ManagedTorrentHandle>>>,
}

impl TorrentSessionManager {
    pub fn new(default_output_dir: PathBuf) -> Self {
        Self {
            default_output_dir,
            session: Arc::new(RwLock::new(None)),
            active_handles: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    pub async fn get_or_init_session(
        &self,
        custom_output_dir: Option<&Path>,
    ) -> FluxaResult<Arc<Session>> {
        let mut guard = self.session.write().await;
        if let Some(ref s) = *guard {
            return Ok(Arc::clone(s));
        }

        let out_dir = custom_output_dir
            .unwrap_or(&self.default_output_dir)
            .to_path_buf();
        if let Err(e) = std::fs::create_dir_all(&out_dir) {
            return Err(FluxaError::Io(format!(
                "Failed to create torrent download dir: {e}"
            )));
        }

        let opts = SessionOptions {
            persistence: None,
            dht: Some(librqbit::DhtSessionConfig {
                persistence: None,
                ..Default::default()
            }),
            ..Default::default()
        };

        let session = Session::new_with_opts(out_dir, opts)
            .await
            .map_err(|e| FluxaError::Protocol(format!("Failed to initialize BitTorrent session: {e}")))?;

        *guard = Some(Arc::clone(&session));
        Ok(session)
    }

    pub async fn add_magnet(
        &self,
        magnet_uri: &str,
        output_folder: &Path,
    ) -> FluxaResult<ManagedTorrentHandle> {
        self.add_magnet_with_files(magnet_uri, output_folder, None).await
    }

    pub async fn add_magnet_with_files(
        &self,
        magnet_uri: &str,
        output_folder: &Path,
        only_files: Option<Vec<usize>>,
    ) -> FluxaResult<ManagedTorrentHandle> {
        let session = self.get_or_init_session(Some(output_folder)).await?;
        let opts = AddTorrentOptions {
            overwrite: true,
            output_folder: Some(output_folder.to_string_lossy().to_string()),
            only_files,
            ..Default::default()
        };

        let res = session
            .add_torrent(AddTorrent::Url(magnet_uri.into()), Some(opts))
            .await
            .map_err(|e| FluxaError::Protocol(format!("Failed to add magnet to session: {e}")))?;

        let handle = res
            .into_handle()
            .ok_or_else(|| FluxaError::Protocol("Magnet did not return torrent handle".into()))?;

        let _ = session.unpause(&handle).await;
        let hex_hash = handle.info_hash().as_string();
        self.active_handles.write().await.insert(hex_hash, Arc::clone(&handle));
        Ok(handle)
    }

    pub async fn add_torrent_file(
        &self,
        torrent_path: &Path,
        output_folder: &Path,
    ) -> FluxaResult<ManagedTorrentHandle> {
        self.add_torrent_file_with_files(torrent_path, output_folder, None).await
    }

    pub async fn add_torrent_file_with_files(
        &self,
        torrent_path: &Path,
        output_folder: &Path,
        only_files: Option<Vec<usize>>,
    ) -> FluxaResult<ManagedTorrentHandle> {
        let session = self.get_or_init_session(Some(output_folder)).await?;
        let bytes = std::fs::read(torrent_path)
            .map_err(|e| FluxaError::Io(format!("Failed to read .torrent file: {e}")))?;

        let opts = AddTorrentOptions {
            overwrite: true,
            output_folder: Some(output_folder.to_string_lossy().to_string()),
            only_files,
            ..Default::default()
        };

        let res = session
            .add_torrent(AddTorrent::from_bytes(bytes), Some(opts))
            .await
            .map_err(|e| FluxaError::Protocol(format!("Failed to add .torrent to session: {e}")))?;

        let handle = res
            .into_handle()
            .ok_or_else(|| FluxaError::Protocol("Torrent did not return torrent handle".into()))?;

        let _ = session.unpause(&handle).await;
        let hex_hash = handle.info_hash().as_string();
        self.active_handles.write().await.insert(hex_hash, Arc::clone(&handle));
        Ok(handle)
    }

    pub async fn add_torrent_bytes(
        &self,
        bytes: Vec<u8>,
        output_folder: &Path,
    ) -> FluxaResult<ManagedTorrentHandle> {
        let session = self.get_or_init_session(Some(output_folder)).await?;
        let opts = AddTorrentOptions {
            overwrite: true,
            output_folder: Some(output_folder.to_string_lossy().to_string()),
            ..Default::default()
        };

        let res = session
            .add_torrent(AddTorrent::from_bytes(bytes), Some(opts))
            .await
            .map_err(|e| FluxaError::Protocol(format!("Failed to add .torrent bytes to session: {e}")))?;

        let handle = res
            .into_handle()
            .ok_or_else(|| FluxaError::Protocol("Torrent did not return torrent handle".into()))?;

        let _ = session.unpause(&handle).await;
        let hex_hash = handle.info_hash().as_string();
        self.active_handles.write().await.insert(hex_hash, Arc::clone(&handle));
        Ok(handle)
    }

    pub fn get_stats(&self, handle: &ManagedTorrentHandle) -> TorrentLiveStats {
        let s = handle.stats();
        let (speed_bps, upload_speed_bps, peers) = if let Some(ref l) = s.live {
            let down = l.download_speed.as_bytes();
            let up = l.upload_speed.as_bytes();
            let p_count = l.snapshot.peer_stats.live;
            (down, up, p_count)
        } else {
            (0, 0, 0)
        };

        let error = if matches!(s.state, librqbit::TorrentStatsState::Error) {
            Some(
                s.error
                    .clone()
                    .unwrap_or_else(|| "BitTorrent engine reported an error".into()),
            )
        } else {
            s.error.clone()
        };

        TorrentLiveStats {
            downloaded_bytes: s.progress_bytes,
            total_bytes: s.total_bytes,
            speed_bps,
            upload_speed_bps,
            peers,
            finished: s.finished,
            file_progress: s.file_progress,
            resolved_name: handle.name(),
            error,
        }
    }

    pub async fn pause_torrent(&self, handle: &ManagedTorrentHandle) -> FluxaResult<()> {
        let session = self.get_or_init_session(None).await?;
        session
            .pause(handle)
            .await
            .map_err(|e| FluxaError::Protocol(format!("Failed to pause torrent: {e}")))?;
        Ok(())
    }

    pub async fn unpause_torrent(&self, handle: &ManagedTorrentHandle) -> FluxaResult<()> {
        let session = self.get_or_init_session(None).await?;
        session
            .unpause(handle)
            .await
            .map_err(|e| FluxaError::Protocol(format!("Failed to unpause torrent: {e}")))?;
        Ok(())
    }

    pub async fn delete_torrent(
        &self,
        handle: &ManagedTorrentHandle,
        delete_files: bool,
    ) -> FluxaResult<()> {
        let hex_hash = handle.info_hash().as_string();
        self.active_handles.write().await.remove(&hex_hash);
        let session = self.get_or_init_session(None).await?;
        session
            .delete(TorrentIdOrHash::Hash(handle.info_hash()), delete_files)
            .await
            .map_err(|e| FluxaError::Protocol(format!("Failed to delete torrent: {e}")))?;
        Ok(())
    }

    pub async fn delete_torrent_by_hash(
        &self,
        info_hash_hex: &str,
        delete_files: bool,
    ) -> FluxaResult<()> {
        let clean_hex = info_hash_hex.trim().to_ascii_lowercase();
        self.active_handles.write().await.remove(&clean_hex);

        let session = self.get_or_init_session(None).await?;
        let match_target = session.with_torrents(|iter| {
            for (id, handle) in iter {
                if handle.info_hash().as_string().eq_ignore_ascii_case(&clean_hex) {
                    return Some((id, Arc::clone(handle)));
                }
            }
            None
        });

        if let Some((id, _handle)) = match_target {
            let _ = session.delete(TorrentIdOrHash::Id(id), delete_files).await;
        }
        Ok(())
    }
}

pub async fn run_supervised_torrent_download<F1, F2, F3>(
    session_mgr: &TorrentSessionManager,
    url_or_path: &str,
    output_dir: &Path,
    is_paused: F1,
    is_cancelled: F2,
    on_progress: F3,
) -> FluxaResult<u64>
where
    F1: Fn() -> bool + Send + 'static,
    F2: Fn() -> bool + Send + 'static,
    F3: FnMut(TorrentLiveStats) + Send,
{
    run_supervised_torrent_download_with_files(
        session_mgr,
        url_or_path,
        output_dir,
        None,
        is_paused,
        is_cancelled,
        on_progress,
    )
    .await
}

pub async fn run_supervised_torrent_download_with_files<F1, F2, F3>(
    session_mgr: &TorrentSessionManager,
    url_or_path: &str,
    output_dir: &Path,
    only_files: Option<Vec<usize>>,
    is_paused: F1,
    is_cancelled: F2,
    mut on_progress: F3,
) -> FluxaResult<u64>
where
    F1: Fn() -> bool + Send + 'static,
    F2: Fn() -> bool + Send + 'static,
    F3: FnMut(TorrentLiveStats) + Send,
{
    let handle = if url_or_path.starts_with("magnet:") {
        session_mgr
            .add_magnet_with_files(url_or_path, output_dir, only_files)
            .await?
    } else {
        let p = Path::new(url_or_path);
        session_mgr
            .add_torrent_file_with_files(p, output_dir, only_files)
            .await?
    };

    let mut max_downloaded_bytes: u64 = 0;

    loop {
        if is_paused() {
            let _ = session_mgr.pause_torrent(&handle).await;
            let _ = session_mgr.delete_torrent(&handle, false).await;
            return Err(FluxaError::Cancelled);
        }
        if is_cancelled() {
            let _ = session_mgr.delete_torrent(&handle, false).await;
            return Err(FluxaError::Cancelled);
        }

        let mut stats = session_mgr.get_stats(&handle);
        if let Some(err_msg) = stats.error.clone() {
            let _ = session_mgr.delete_torrent(&handle, false).await;
            return Err(FluxaError::Protocol(format!("Torrent error: {err_msg}")));
        }
        max_downloaded_bytes = max_downloaded_bytes.max(stats.downloaded_bytes);
        stats.downloaded_bytes = max_downloaded_bytes;

        let is_finished = stats.finished
            || (stats.total_bytes > 0 && stats.downloaded_bytes >= stats.total_bytes);
        if is_finished {
            stats.finished = true;
            stats.downloaded_bytes = stats.total_bytes.max(max_downloaded_bytes);
            on_progress(stats.clone());
            let _ = session_mgr.delete_torrent(&handle, false).await;
            return Ok(stats.downloaded_bytes);
        }

        on_progress(stats);
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MagnetSpec {
    pub info_hash_hex: String,
    pub display_name: Option<String>,
    pub trackers: Vec<String>,
    pub web_seeds: Vec<String>,
    pub exact_length: Option<u64>,
}

/// Parses a `magnet:?xt=urn:btih:...` URI into a `MagnetSpec`.
pub fn parse_magnet_uri(uri_str: &str) -> FluxaResult<MagnetSpec> {
    let parsed = Url::parse(uri_str).map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;
    if parsed.scheme() != "magnet" {
        return Err(FluxaError::InvalidUrl("Expected magnet: scheme".into()));
    }

    let mut info_hash_hex: Option<String> = None;
    let mut display_name: Option<String> = None;
    let mut trackers = Vec::new();
    let mut web_seeds = Vec::new();
    let mut exact_length: Option<u64> = None;

    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "xt" => {
                if let Some(hash) = v
                    .strip_prefix("urn:btih:")
                    .or_else(|| v.strip_prefix("URN:BTIH:"))
                {
                    let clean = hash.trim();
                    if clean.len() == 40 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
                        info_hash_hex = Some(clean.to_ascii_lowercase());
                    } else if clean.len() == 32 {
                        // Base32 encoded info_hash
                        if let Some(decoded) = decode_base32_btih(clean) {
                            info_hash_hex = Some(hex::encode(decoded));
                        }
                    }
                }
            }
            "dn" => {
                if let Ok(decoded) = percent_decode_str(&v).decode_utf8() {
                    display_name = Some(decoded.into_owned());
                }
            }
            "tr" => {
                trackers.push(v.into_owned());
            }
            "ws" => {
                web_seeds.push(v.into_owned());
            }
            "xl" => {
                exact_length = v.parse::<u64>().ok();
            }
            _ => {}
        }
    }

    let info_hash_hex = info_hash_hex
        .ok_or_else(|| FluxaError::InvalidUrl("Magnet URI missing valid xt=urn:btih:".into()))?;

    Ok(MagnetSpec {
        info_hash_hex,
        display_name,
        trackers,
        web_seeds,
        exact_length,
    })
}

fn decode_base32_btih(input: &str) -> Option<[u8; 20]> {
    let mut bits = 0u32;
    let mut bit_count = 0u32;
    let mut out = Vec::with_capacity(20);
    for ch in input.chars() {
        let val: u32 = match ch.to_ascii_uppercase() {
            'A'..='Z' => (ch.to_ascii_uppercase() as u32) - ('A' as u32),
            '2'..='7' => (ch as u32) - ('2' as u32) + 26,
            _ => return None,
        };
        bits = (bits << 5) | val;
        bit_count += 5;
        if bit_count >= 8 {
            bit_count -= 8;
            out.push(((bits >> bit_count) & 0xFF) as u8);
        }
    }
    out.try_into().ok()
}

/// Minimal Bencode value AST for `.torrent` parsing and `info` dictionary hashing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BencodeValue {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<BencodeValue>),
    Dict(BTreeMap<Vec<u8>, BencodeValue>),
}

impl BencodeValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Bytes(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&BTreeMap<Vec<u8>, BencodeValue>> {
        match self {
            Self::Dict(d) => Some(d),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentMeta {
    pub name: String,
    pub info_hash_hex: String,
    pub piece_length: u64,
    pub piece_hashes: Vec<[u8; 20]>,
    pub files: Vec<TorrentFileEntry>,
    pub total_size: u64,
    pub trackers: Vec<String>,
    pub web_seeds: Vec<String>,
}

/// Parses a `.torrent` file from disk and computes its exact SHA-1 `info_hash`.
pub fn parse_torrent_file(path: &Path) -> FluxaResult<TorrentMeta> {
    let bytes = std::fs::read(path).map_err(|e| FluxaError::Io(format!("Failed to read .torrent file {}: {e}", path.display())))?;
    parse_torrent_bytes(&bytes)
}

/// Parses a `.torrent` file and computes its exact SHA-1 `info_hash`.
pub fn parse_torrent_bytes(raw: &[u8]) -> FluxaResult<TorrentMeta> {
    let (val, _, info_slice) = parse_bencode_item(raw, 0, true, 0)?;
    let root = val
        .as_dict()
        .ok_or_else(|| FluxaError::Protocol("Torrent root must be a Bencode dictionary".into()))?;

    let info_bytes = info_slice
        .ok_or_else(|| FluxaError::Protocol("Torrent missing info dictionary".into()))?;
    let mut sha = Sha1::new();
    sha.update(info_bytes);
    let info_hash_hex = hex::encode(sha.finalize());

    let info = root
        .get(b"info".as_slice())
        .and_then(|v| v.as_dict())
        .ok_or_else(|| FluxaError::Protocol("Invalid info dictionary".into()))?;

    let name = info
        .get(b"name".as_slice())
        .and_then(|v| v.as_str())
        .unwrap_or("torrent-download")
        .to_string();

    let is_unsafe_component = |s: &str| {
        s.is_empty()
            || s == "."
            || s == ".."
            || s.contains("..")
            || s.contains('/')
            || s.contains('\\')
            || s.contains(':')
            || s.contains('\0')
    };
    if is_unsafe_component(&name) {
        return Err(FluxaError::SecurityViolation(
            "Unsafe path or traversal in torrent name".into(),
        ));
    }

    let raw_piece_length = info
        .get(b"piece length".as_slice())
        .and_then(|v| v.as_int())
        .unwrap_or(262_144);
    if raw_piece_length <= 0 {
        return Err(FluxaError::Protocol(
            "Invalid non-positive torrent piece length".into(),
        ));
    }
    let piece_length = raw_piece_length as u64;

    let pieces_raw = match info.get(b"pieces".as_slice()) {
        Some(BencodeValue::Bytes(b)) => b.as_slice(),
        _ => &[],
    };
    if pieces_raw.len() % 20 != 0 {
        return Err(FluxaError::Protocol(
            "Torrent pieces byte string is not a multiple of 20".into(),
        ));
    }
    let piece_hashes: Vec<[u8; 20]> = pieces_raw.as_chunks::<20>().0.to_vec();

    let mut files = Vec::new();
    if let Some(BencodeValue::List(file_list)) = info.get(b"files".as_slice()) {
        for (idx, item) in file_list.iter().enumerate() {
            if let Some(fd) = item.as_dict() {
                let raw_len = fd
                    .get(b"length".as_slice())
                    .and_then(|v| v.as_int())
                    .unwrap_or(0);
                if raw_len < 0 {
                    return Err(FluxaError::Protocol("Negative file length in torrent".into()));
                }
                let len = raw_len as u64;
                let rel_path = match fd.get(b"path".as_slice()) {
                    Some(BencodeValue::List(parts)) => {
                        let mut segs = Vec::with_capacity(parts.len());
                        for p in parts {
                            if let Some(s) = p.as_str() {
                                if is_unsafe_component(s) {
                                    return Err(FluxaError::SecurityViolation(
                                        "Path traversal in torrent file entry".into(),
                                    ));
                                }
                                segs.push(s);
                            }
                        }
                        if segs.is_empty() {
                            format!("file_{idx}")
                        } else {
                            segs.join("/")
                        }
                    }
                    _ => format!("file_{idx}"),
                };
                files.push(TorrentFileEntry {
                    index: idx,
                    path: rel_path,
                    size: len,
                    selected: true,
                });
            }
        }
    } else {
        let raw_len = info
            .get(b"length".as_slice())
            .and_then(|v| v.as_int())
            .unwrap_or(0);
        if raw_len < 0 {
            return Err(FluxaError::Protocol("Negative file length in torrent".into()));
        }
        let len = raw_len as u64;
        files.push(TorrentFileEntry {
            index: 0,
            path: name.clone(),
            size: len,
            selected: true,
        });
    }

    let total_size = files
        .iter()
        .try_fold(0u64, |acc, f| acc.checked_add(f.size))
        .ok_or_else(|| FluxaError::Protocol("Torrent total size overflow".into()))?;

    let mut trackers = Vec::new();
    if let Some(ann) = root.get(b"announce".as_slice()).and_then(|v| v.as_str()) {
        trackers.push(ann.to_string());
    }
    if let Some(BencodeValue::List(tiers)) = root.get(b"announce-list".as_slice()) {
        for tier in tiers {
            if let BencodeValue::List(urls) = tier {
                for u in urls {
                    if let Some(s) = u.as_str() {
                        if !trackers.contains(&s.to_string()) {
                            trackers.push(s.to_string());
                        }
                    }
                }
            }
        }
    }

    let mut web_seeds = Vec::new();
    match root.get(b"url-list".as_slice()) {
        Some(BencodeValue::Bytes(b)) => {
            if let Ok(s) = std::str::from_utf8(b) {
                web_seeds.push(s.to_string());
            }
        }
        Some(BencodeValue::List(list)) => {
            for item in list {
                if let Some(s) = item.as_str() {
                    web_seeds.push(s.to_string());
                }
            }
        }
        _ => {}
    }

    Ok(TorrentMeta {
        name,
        info_hash_hex,
        piece_length,
        piece_hashes,
        files,
        total_size,
        trackers,
        web_seeds,
    })
}

const MAX_BENCODE_DEPTH: usize = 64;

fn parse_bencode_item(
    buf: &[u8],
    pos: usize,
    capture_info: bool,
    depth: usize,
) -> FluxaResult<(BencodeValue, usize, Option<&[u8]>)> {
    if depth > MAX_BENCODE_DEPTH {
        return Err(FluxaError::Protocol(
            "Bencode nesting depth exceeded".into(),
        ));
    }
    if pos >= buf.len() {
        return Err(FluxaError::Protocol("Unexpected EOF in Bencode".into()));
    }
    match buf[pos] {
        b'i' => {
            let end = buf[pos + 1..]
                .iter()
                .position(|&b| b == b'e')
                .ok_or_else(|| FluxaError::Protocol("Unterminated Bencode integer".into()))?
                + pos
                + 1;
            let s = std::str::from_utf8(&buf[pos + 1..end])
                .map_err(|_| FluxaError::Protocol("Invalid integer UTF-8".into()))?;
            let n = s
                .parse::<i64>()
                .map_err(|_| FluxaError::Protocol("Invalid Bencode integer".into()))?;
            Ok((BencodeValue::Int(n), end + 1, None))
        }
        b'l' => {
            let mut cur = pos + 1;
            let mut items = Vec::new();
            let mut captured = None;
            while cur < buf.len() && buf[cur] != b'e' {
                let (v, next, cap) = parse_bencode_item(buf, cur, false, depth + 1)?;
                if cap.is_some() {
                    captured = cap;
                }
                items.push(v);
                cur = next;
            }
            if cur >= buf.len() {
                return Err(FluxaError::Protocol("Unterminated Bencode list".into()));
            }
            Ok((BencodeValue::List(items), cur + 1, captured))
        }
        b'd' => {
            let mut cur = pos + 1;
            let mut map = BTreeMap::new();
            let mut captured = None;
            while cur < buf.len() && buf[cur] != b'e' {
                let (k_val, val_start, _) = parse_bencode_item(buf, cur, false, depth + 1)?;
                let BencodeValue::Bytes(key_bytes) = k_val else {
                    return Err(FluxaError::Protocol("Bencode dict key must be bytes".into()));
                };
                let is_info_key = capture_info && key_bytes.as_slice() == b"info";
                let (v_val, next, inner_cap) =
                    parse_bencode_item(buf, val_start, false, depth + 1)?;
                if is_info_key {
                    captured = Some(&buf[val_start..next]);
                } else if inner_cap.is_some() {
                    captured = inner_cap;
                }
                map.insert(key_bytes, v_val);
                cur = next;
            }
            if cur >= buf.len() {
                return Err(FluxaError::Protocol("Unterminated Bencode dict".into()));
            }
            Ok((BencodeValue::Dict(map), cur + 1, captured))
        }
        b'0'..=b'9' => {
            let colon = buf[pos..]
                .iter()
                .position(|&b| b == b':')
                .ok_or_else(|| FluxaError::Protocol("Missing colon in Bencode bytes".into()))?
                + pos;
            let len_str = std::str::from_utf8(&buf[pos..colon])
                .map_err(|_| FluxaError::Protocol("Invalid byte length".into()))?;
            let len = len_str
                .parse::<usize>()
                .map_err(|_| FluxaError::Protocol("Invalid byte length number".into()))?;
            let start = colon + 1;
            let end = start
                .checked_add(len)
                .ok_or_else(|| FluxaError::Protocol("Bencode byte length overflow".into()))?;
            if end > buf.len() {
                return Err(FluxaError::Protocol("Bencode bytes exceed buffer".into()));
            }
            Ok((BencodeValue::Bytes(buf[start..end].to_vec()), end, None))
        }
        other => Err(FluxaError::Protocol(format!(
            "Unexpected Bencode token: 0x{other:02x}"
        ))),
    }
}

/// Orders piece indices according to sequential vs rarest-first/spread strategy,
/// filtered to only pieces overlapping the user's selected files.
pub fn schedule_pieces_for_selected_files(
    meta: &TorrentMeta,
    selected_file_indices: &[usize],
    sequential: bool,
) -> Vec<usize> {
    if meta.piece_length == 0 || meta.piece_hashes.is_empty() {
        return Vec::new();
    }

    let mut needed_pieces = Vec::new();
    let mut file_cursor = 0u64;

    for file in &meta.files {
        let f_start = file_cursor;
        let f_end = file_cursor + file.size;
        file_cursor = f_end;

        let is_selected = if selected_file_indices.is_empty() {
            file.selected
        } else {
            selected_file_indices.contains(&file.index)
        };

        if is_selected && file.size > 0 {
            let first_piece = (f_start / meta.piece_length) as usize;
            let last_piece = ((f_end - 1) / meta.piece_length) as usize;
            for p in first_piece..=last_piece.min(meta.piece_hashes.len() - 1) {
                if !needed_pieces.contains(&p) {
                    needed_pieces.push(p);
                }
            }
        }
    }

    if !sequential && needed_pieces.len() > 2 {
        // Prioritize first and last piece (for media previewing) then stride through middle
        let first = needed_pieces.remove(0);
        let last = needed_pieces.pop().unwrap();
        let mut reordered = vec![first, last];
        reordered.extend(needed_pieces);
        return reordered;
    }

    needed_pieces
}

/// Verifies a downloaded torrent piece against its expected 20-byte SHA-1 hash.
pub fn verify_piece_sha1(piece_bytes: &[u8], expected_hash: &[u8; 20]) -> bool {
    let mut hasher = Sha1::new();
    hasher.update(piece_bytes);
    let actual: [u8; 20] = hasher.finalize().into();
    &actual == expected_hash
}

/// Downloads selected files of a torrent via BEP-19 HTTP WebSeeds with piece SHA-1 verification.
pub async fn download_torrent_via_webseed<F>(
    meta: &TorrentMeta,
    selected_indices: &[usize],
    sequential: bool,
    proxy: Option<&ProxyConfig>,
    output_dir: &Path,
    mut on_progress: F,
) -> FluxaResult<u64>
where
    F: FnMut(u64) + Send,
{
    let seed_url = meta
        .web_seeds
        .first()
        .ok_or_else(|| FluxaError::Protocol("No active peers or web seeds available".into()))?;

    let pieces = schedule_pieces_for_selected_files(meta, selected_indices, sequential);
    let client = build_http_client(proxy, HttpClientOptions::default())?;
    let out_file = output_dir.join(&meta.name);
    let writer =
        fluxa_engine::PositionalFileWriter::open_or_create(&out_file, Some(meta.total_size))?;

    let mut downloaded = 0u64;
    for piece_idx in pieces {
        let start = (piece_idx as u64) * meta.piece_length;
        let end = ((start + meta.piece_length) - 1).min(meta.total_size - 1);
        let bytes = client
            .get(seed_url)
            .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
            .send()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?
            .bytes()
            .await
            .map_err(|e| FluxaError::Network(e.to_string()))?;

        if !verify_piece_sha1(&bytes, &meta.piece_hashes[piece_idx]) {
            return Err(FluxaError::ChecksumMismatch {
                algo: "sha1-piece".into(),
                expected: hex::encode(meta.piece_hashes[piece_idx]),
                actual: "corrupted-piece".into(),
            });
        }

        writer.write_all_at(start, &bytes)?;
        downloaded += bytes.len() as u64;
        on_progress(downloaded);
    }

    writer.sync_all()?;
    Ok(downloaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnet_parser_handles_hex_and_trackers() {
        let uri = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu%2026.04&tr=https%3A%2F%2Ftracker.example.com%2Fannounce";
        let spec = parse_magnet_uri(uri).unwrap();
        assert_eq!(
            spec.info_hash_hex,
            "0123456789abcdef0123456789abcdef01234567"
        );
        assert_eq!(spec.display_name.as_deref(), Some("Ubuntu 26.04"));
        assert_eq!(spec.trackers.len(), 1);
    }

    #[test]
    fn bencode_torrent_parser_and_piece_selection() {
        let piece_data = b"0123456789abcdef0123";
        let mut sha = Sha1::new();
        sha.update(piece_data);
        let p_hash: [u8; 20] = sha.finalize().into();

        // Build a valid single-file bencoded torrent
        let mut raw = Vec::new();
        raw.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod6:lengthi20e4:name8:test.bin12:piece lengthi20e6:pieces20:");
        raw.extend_from_slice(&p_hash);
        raw.extend_from_slice(b"ee");

        let meta = parse_torrent_bytes(&raw).unwrap();
        assert_eq!(meta.name, "test.bin");
        assert_eq!(meta.total_size, 20);
        assert_eq!(meta.piece_hashes.len(), 1);
        assert!(verify_piece_sha1(piece_data, &meta.piece_hashes[0]));

        let scheduled = schedule_pieces_for_selected_files(&meta, &[0], true);
        assert_eq!(scheduled, vec![0]);
    }

    #[tokio::test]
    async fn test_librqbit_session_manager_add_and_stats() {
        let dir = tempfile::tempdir().unwrap();
        let piece_data = b"0123456789abcdef0123";
        let mut sha = Sha1::new();
        sha.update(piece_data);
        let p_hash: [u8; 20] = sha.finalize().into();

        let mut raw = Vec::new();
        raw.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod6:lengthi20e4:name8:test.bin12:piece lengthi20e6:pieces20:");
        raw.extend_from_slice(&p_hash);
        raw.extend_from_slice(b"ee");

        let torrent_path = dir.path().join("test.torrent");
        std::fs::write(&torrent_path, raw).unwrap();

        let mgr = TorrentSessionManager::new(dir.path().to_path_buf());
        let handle = mgr.add_torrent_file(&torrent_path, dir.path()).await.unwrap();
        let stats = mgr.get_stats(&handle);
        assert_eq!(stats.downloaded_bytes, 0);
        assert_eq!(stats.total_bytes, 20);
        assert!(!stats.finished);
    }

    #[tokio::test]
    async fn test_librqbit_session_manager_delete_torrent_releases_files() {
        let dir = tempfile::tempdir().unwrap();
        let piece_data = b"0123456789abcdef0123";
        let mut sha = Sha1::new();
        sha.update(piece_data);
        let p_hash: [u8; 20] = sha.finalize().into();

        let mut raw = Vec::new();
        raw.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod6:lengthi20e4:name8:test.bin12:piece lengthi20e6:pieces20:");
        raw.extend_from_slice(&p_hash);
        raw.extend_from_slice(b"ee");

        let torrent_path = dir.path().join("test.torrent");
        std::fs::write(&torrent_path, raw).unwrap();

        // Write complete payload file before adding
        let payload_path = dir.path().join("test.bin");
        std::fs::write(&payload_path, piece_data).unwrap();

        let mgr = TorrentSessionManager::new(dir.path().to_path_buf());
        let handle = mgr.add_torrent_file(&torrent_path, dir.path()).await.unwrap();

        // Delete from session without deleting files on disk
        mgr.delete_torrent(&handle, false).await.unwrap();

        // File handle must be released; we should be able to open with write access and remove without sharing violation
        let open_res = std::fs::OpenOptions::new()
            .write(true)
            .truncate(false)
            .open(&payload_path);
        assert!(open_res.is_ok(), "File must not be locked after delete_torrent");

        let rem_res = std::fs::remove_file(&payload_path);
        assert!(rem_res.is_ok(), "File must be deletable without sharing violation");
    }

    #[test]
    fn bencode_parser_rejects_deeply_nested_lists_without_stack_overflow() {
        let mut deeply_nested = vec![b'l'; 10_000];
        deeply_nested.extend(std::iter::repeat_n(b'e', 10_000));
        let err = parse_torrent_bytes(&deeply_nested).unwrap_err();
        assert!(
            matches!(err, FluxaError::Protocol(ref m) if m.contains("nesting depth")),
            "expected Protocol(nesting depth exceeded), got: {err:?}"
        );
    }

    #[tokio::test]
    async fn run_supervised_torrent_cancel_preserves_files_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let piece_data = b"0123456789abcdef0123";
        let mut sha = Sha1::new();
        sha.update(piece_data);
        let p_hash: [u8; 20] = sha.finalize().into();

        let mut raw = Vec::new();
        raw.extend_from_slice(b"d8:announce24:http://tracker.local/ann4:infod6:lengthi20e4:name12:preserve.bin12:piece lengthi20e6:pieces20:");
        raw.extend_from_slice(&p_hash);
        raw.extend_from_slice(b"ee");

        let torrent_path = dir.path().join("preserve.torrent");
        std::fs::write(&torrent_path, raw).unwrap();
        let payload_path = dir.path().join("preserve.bin");
        std::fs::write(&payload_path, b"partial-content").unwrap();

        let mgr = TorrentSessionManager::new(dir.path().to_path_buf());
        let res = run_supervised_torrent_download(
            &mgr,
            &torrent_path.to_string_lossy(),
            dir.path(),
            || false,
            || true, // cancelled immediately
            |_| {},
        )
        .await;
        assert!(matches!(res, Err(FluxaError::Cancelled)));
        assert!(
            payload_path.exists(),
            "cancelling supervised torrent worker must NOT delete files on disk"
        );
    }
}
