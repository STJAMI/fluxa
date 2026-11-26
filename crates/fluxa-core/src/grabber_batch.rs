//! Site Grabber crawler, pattern batch expander (`file[001-100].jpg`),
//! batch link checker, external manager importers (IDM/FDM/Motrix/Metalink),
//! and single-file `.fluxabak` backup & restore.
//! Blueprint §5, §10, Phases 7 & 8.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use dom_query::Document;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use fluxa_common::{
    AppSettings, Category, DailyStats, DownloadItem, FluxaError, FluxaResult, GrabbedFileCandidate,
    LinkCheckItem, ProxyConfig, QueueConfig, ScheduleConfig, SiteGrabberRequest, SiteRule,
};
use fluxa_engine::{
    build_http_client, filename_from_url, parse_metalink_xml, probe_url, HttpClientOptions,
};
use glob::Pattern;
use regex::Regex;
use serde::{Deserialize, Serialize};
use url::Url;

/// Expands a bracketed batch pattern such as `https://example.com/img_[001-010].jpg`
/// or `https://example.com/part_[a-d].zip` into concrete URLs (Blueprint §5 & Phase 7).
pub fn expand_batch_pattern(pattern: &str) -> FluxaResult<Vec<String>> {
    let re = Regex::new(r"\[([0-9]+)-([0-9]+)\]|\[([a-zA-Z])-([a-zA-Z])\]")
        .map_err(|e| FluxaError::Protocol(e.to_string()))?;

    let Some(caps) = re.captures(pattern) else {
        return Ok(vec![pattern.trim().to_string()]);
    };

    let full_match = caps.get(0).unwrap();
    let prefix = &pattern[..full_match.start()];
    let suffix = &pattern[full_match.end()..];

    let mut out = Vec::new();
    if let (Some(start_m), Some(end_m)) = (caps.get(1), caps.get(2)) {
        let start_s = start_m.as_str();
        let end_s = end_m.as_str();
        let width = start_s.len();
        let start_n: u64 = start_s
            .parse()
            .map_err(|_| FluxaError::InvalidUrl("Invalid numeric range start".into()))?;
        let end_n: u64 = end_s
            .parse()
            .map_err(|_| FluxaError::InvalidUrl("Invalid numeric range end".into()))?;
        if end_n < start_n || (end_n - start_n) > 10_000 {
            return Err(FluxaError::InvalidUrl(
                "Numeric batch range must be ascending and <= 10,000 items".into(),
            ));
        }
        for n in start_n..=end_n {
            let formatted = format!("{n:0>width$}");
            out.push(format!("{prefix}{formatted}{suffix}"));
        }
    } else if let (Some(start_c), Some(end_c)) = (caps.get(3), caps.get(4)) {
        let sc = start_c.as_str().chars().next().unwrap();
        let ec = end_c.as_str().chars().next().unwrap();
        if (ec as u32) < (sc as u32) || (ec as u32) - (sc as u32) > 26 {
            return Err(FluxaError::InvalidUrl("Invalid character range".into()));
        }
        for code in (sc as u8)..=(ec as u8) {
            out.push(format!("{prefix}{}{suffix}", code as char));
        }
    }

    Ok(out)
}

/// Evaluates whether `path` is permitted by `robots.txt` rules for `User-agent: *`.
pub fn is_allowed_by_robots_txt(robots_txt: &str, url_path: &str) -> bool {
    let mut in_wildcard_agent = false;
    let mut disallows: Vec<String> = Vec::new();

    for raw_line in robots_txt.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "user-agent" {
                in_wildcard_agent = val == "*";
            } else if key == "disallow" && in_wildcard_agent && !val.is_empty() {
                disallows.push(val.to_string());
            }
        }
    }

    !disallows.iter().any(|rule| url_path.starts_with(rule))
}

/// Crawls a website up to `req.max_depth` (1..=5) and returns matching downloadable files
/// for the Site Grabber preview tree (Blueprint §10 & Phase 7).
pub async fn crawl_site_grabber(
    req: &SiteGrabberRequest,
    categories: &[Category],
    proxy: Option<&ProxyConfig>,
) -> FluxaResult<Vec<GrabbedFileCandidate>> {
    let start_url =
        Url::parse(&req.start_url).map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;
    let start_host = start_url.host_str().unwrap_or("").to_ascii_lowercase();
    let max_depth = req.max_depth.clamp(1, 5);
    let max_files = req.max_files.clamp(1, 2000);

    let client = build_http_client(
        proxy,
        HttpClientOptions {
            timeout: Some(Duration::from_secs(12)),
            ..HttpClientOptions::default()
        },
    )?;

    let robots_txt = if req.respect_robots_txt {
        if let Ok(robots_url) = start_url.join("/robots.txt") {
            match client.get(robots_url).send().await {
                Ok(resp) if resp.status().is_success() => resp.text().await.unwrap_or_default(),
                _ => String::new(),
            }
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    let include_globs: Vec<Pattern> = req
        .include_patterns
        .iter()
        .filter_map(|p| Pattern::new(p).ok())
        .collect();
    let exclude_globs: Vec<Pattern> = req
        .exclude_patterns
        .iter()
        .filter_map(|p| Pattern::new(p).ok())
        .collect();

    let mut visited_urls: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(Url, u8)> = VecDeque::new();
    queue.push_back((start_url.clone(), 0));
    visited_urls.insert(start_url.to_string());

    let mut candidates: Vec<GrabbedFileCandidate> = Vec::new();

    while let Some((current_url, depth)) = queue.pop_front() {
        if candidates.len() >= max_files {
            break;
        }
        if req.respect_robots_txt
            && !robots_txt.is_empty()
            && !is_allowed_by_robots_txt(&robots_txt, current_url.path())
        {
            continue;
        }

        if req.politeness_delay_ms > 0 && depth > 0 {
            tokio::time::sleep(Duration::from_millis(req.politeness_delay_ms.min(2000))).await;
        }

        let Ok(resp) = client.get(current_url.clone()).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if content_type.contains("text/html") {
            let Ok(html) = resp.text().await else {
                continue;
            };
            let links = extract_links_from_html(&current_url, &html);
            for link in links {
                let link_str = link.to_string();
                if visited_urls.contains(&link_str) {
                    continue;
                }
                visited_urls.insert(link_str.clone());

                if req.same_domain_only
                    && link.host_str().unwrap_or("").to_ascii_lowercase() != start_host
                {
                    continue;
                }
                if req.respect_robots_txt
                    && !robots_txt.is_empty()
                    && !is_allowed_by_robots_txt(&robots_txt, link.path())
                {
                    continue;
                }

                let file_name = filename_from_url(&link_str);
                let ext = file_name
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .unwrap_or_default();

                let is_html_page =
                    ext.is_empty() || ext == "html" || ext == "htm" || ext == "php" || ext == "asp";

                if is_html_page {
                    if depth < max_depth {
                        queue.push_back((link, depth + 1));
                    }
                } else if matches_grabber_filters(
                    &link_str,
                    &ext,
                    &include_globs,
                    &exclude_globs,
                    &req.allowed_extensions,
                ) {
                    let cat_id = match_category_for_extension(&ext, categories);
                    candidates.push(GrabbedFileCandidate {
                        url: link_str,
                        file_name,
                        depth: depth + 1,
                        content_type: None,
                        size: None,
                        category_id: cat_id,
                        selected: true,
                    });
                    if candidates.len() >= max_files {
                        break;
                    }
                } else if depth < max_depth {
                    queue.push_back((link, depth + 1));
                }
            }
        }
    }

    Ok(candidates)
}

fn extract_links_from_html(base: &Url, html: &str) -> Vec<Url> {
    let doc = Document::from(html);
    let mut urls = Vec::new();

    for sel in ["a[href]", "img[src]", "video[src]", "source[src]", "audio[src]"] {
        let attr_name = if sel.ends_with("[href]") { "href" } else { "src" };
        for node in doc.select(sel).iter() {
            if let Some(val) = node.attr(attr_name) {
                let raw = val.trim();
                if raw.is_empty()
                    || raw.starts_with("javascript:")
                    || raw.starts_with("mailto:")
                    || raw.starts_with('#')
                {
                    continue;
                }
                if let Ok(resolved) = base.join(raw) {
                    if resolved.scheme() == "http" || resolved.scheme() == "https" {
                        urls.push(resolved);
                    }
                }
            }
        }
    }
    urls
}

fn matches_grabber_filters(
    url_str: &str,
    ext: &str,
    include_globs: &[Pattern],
    exclude_globs: &[Pattern],
    allowed_exts: &[String],
) -> bool {
    if !exclude_globs.is_empty() && exclude_globs.iter().any(|g| g.matches(url_str)) {
        return false;
    }
    if !include_globs.is_empty() && !include_globs.iter().any(|g| g.matches(url_str)) {
        return false;
    }
    if !allowed_exts.is_empty()
        && !allowed_exts
            .iter()
            .any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(ext))
    {
        return false;
    }
    true
}

pub fn match_category_for_extension(ext: &str, categories: &[Category]) -> String {
    let clean = ext.trim_start_matches('.').to_ascii_lowercase();
    for cat in categories {
        if cat
            .extensions
            .iter()
            .any(|e| e.eq_ignore_ascii_case(&clean))
        {
            return cat.id.clone();
        }
    }
    "other".to_string()
}

/// Batch URL link checker (Blueprint §5: "Link checker and a batch URL tester to find dead links").
pub async fn check_links_batch(
    urls: &[String],
    proxy: Option<&ProxyConfig>,
) -> Vec<LinkCheckItem> {
    let mut out = Vec::with_capacity(urls.len());
    for u in urls {
        let trimmed = u.trim();
        if trimmed.is_empty() {
            continue;
        }
        match probe_url(trimmed, &BTreeMap::new(), None, None, None, proxy).await {
            Ok(p) => out.push(LinkCheckItem {
                url: trimmed.to_string(),
                alive: true,
                status_code: Some(200),
                file_name: Some(p.file_name),
                size: p.size,
                accept_ranges: p.accept_ranges,
                error: None,
            }),
            Err(err) => out.push(LinkCheckItem {
                url: trimmed.to_string(),
                alive: false,
                status_code: None,
                file_name: None,
                size: None,
                accept_ranges: false,
                error: Some(err.to_string()),
            }),
        }
    }
    out
}

/// Parses external download lists from IDM (`.ef2`), Metalink (`.meta4`), JSON (FDM/Motrix), or plain text.
pub fn parse_external_import_urls(format: &str, content: &str) -> FluxaResult<Vec<String>> {
    let fmt = format.trim().to_ascii_lowercase();
    if fmt == "metalink" || fmt == "meta4" || content.trim_start().starts_with("<?xml") {
        let specs = parse_metalink_xml(content)?;
        return Ok(specs
            .into_iter()
            .filter_map(|s| s.urls.into_iter().next())
            .collect());
    }

    if fmt == "ef2" || content.contains("<\r\n") || content.contains("<\n") {
        let mut urls = Vec::new();
        for line in content.lines() {
            let t = line.trim();
            if t.starts_with("http://") || t.starts_with("https://") || t.starts_with("ftp://") {
                urls.push(t.to_string());
            }
        }
        return Ok(urls);
    }

    if let Ok(json_val) = serde_json::from_str::<serde_json::Value>(content) {
        let mut urls = Vec::new();
        collect_urls_from_json(&json_val, &mut urls);
        if !urls.is_empty() {
            return Ok(urls);
        }
    }

    // Plain text fallback (one URL per line)
    Ok(content
        .lines()
        .map(|l| l.trim())
        .filter(|l| {
            l.starts_with("http://")
                || l.starts_with("https://")
                || l.starts_with("ftp://")
                || l.starts_with("magnet:")
        })
        .map(|s| s.to_string())
        .collect())
}

fn collect_urls_from_json(val: &serde_json::Value, out: &mut Vec<String>) {
    match val {
        serde_json::Value::String(s) => {
            if s.starts_with("http://") || s.starts_with("https://") || s.starts_with("magnet:") {
                out.push(s.clone());
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_urls_from_json(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::String(u)) = map.get("url") {
                out.push(u.clone());
            } else {
                for v in map.values() {
                    collect_urls_from_json(v, out);
                }
            }
        }
        _ => {}
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FluxaBackupArchive {
    pub version: u32,
    pub settings: AppSettings,
    pub categories: Vec<Category>,
    pub queues: Vec<QueueConfig>,
    pub schedules: Vec<ScheduleConfig>,
    pub site_rules: Vec<SiteRule>,
    pub stats_daily: Vec<DailyStats>,
    pub downloads: Vec<DownloadItem>,
}

/// Writes a compressed `.fluxabak` single-file backup (Blueprint §5 & Phase 8).
pub fn write_backup_file(path: &Path, archive: &FluxaBackupArchive) -> FluxaResult<()> {
    let json_bytes =
        serde_json::to_vec_pretty(archive).map_err(|e| FluxaError::Io(e.to_string()))?;
    let file = File::create(path)?;
    let mut encoder = GzEncoder::new(file, Compression::default());
    encoder.write_all(&json_bytes)?;
    encoder.finish()?;
    Ok(())
}

/// Maximum allowed decompressed `.fluxabak` JSON size (64 MiB) to prevent gzip-bomb OOM.
pub const MAX_BACKUP_DECOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;

/// Reads and decompresses a `.fluxabak` single-file backup with a 64 MiB decompressed cap.
pub fn read_backup_file(path: &Path) -> FluxaResult<FluxaBackupArchive> {
    let file = File::open(path)?;
    let decoder = GzDecoder::new(file);
    let mut limited = decoder.take(MAX_BACKUP_DECOMPRESSED_BYTES + 1);
    let mut json_bytes = Vec::new();
    limited.read_to_end(&mut json_bytes)?;
    if (json_bytes.len() as u64) > MAX_BACKUP_DECOMPRESSED_BYTES {
        return Err(FluxaError::SecurityViolation(format!(
            "Backup archive exceeds maximum decompressed size of {MAX_BACKUP_DECOMPRESSED_BYTES} bytes"
        )));
    }
    serde_json::from_slice(&json_bytes).map_err(|e| FluxaError::Protocol(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluxa_testserver::TestServerHandle;

    #[test]
    fn batch_pattern_expands_zero_padded_numbers_and_letters() {
        let urls = expand_batch_pattern("https://cdn.example.com/img_[008-010].jpg").unwrap();
        assert_eq!(
            urls,
            vec![
                "https://cdn.example.com/img_008.jpg",
                "https://cdn.example.com/img_009.jpg",
                "https://cdn.example.com/img_010.jpg"
            ]
        );

        let alpha = expand_batch_pattern("https://cdn.example.com/part_[a-c].rar").unwrap();
        assert_eq!(alpha.len(), 3);
    }

    #[tokio::test]
    async fn site_grabber_crawls_depth_and_respects_robots_txt() {
        let srv = TestServerHandle::start().await;
        let req = SiteGrabberRequest {
            start_url: srv.url("/site/index.html"),
            max_depth: 2,
            same_domain_only: true,
            respect_robots_txt: true,
            include_patterns: Vec::new(),
            exclude_patterns: Vec::new(),
            allowed_extensions: Vec::new(),
            min_size_bytes: None,
            max_size_bytes: None,
            max_files: 50,
            concurrency: 2,
            politeness_delay_ms: 0,
        };

        let no_proxy = ProxyConfig::none();
        let found = crawl_site_grabber(&req, &[], Some(&no_proxy)).await.unwrap();
        let urls: Vec<&str> = found.iter().map(|c| c.url.as_str()).collect();
        // `/site/private/secret.zip` must be excluded by robots.txt!
        assert!(!urls.iter().any(|u| u.contains("secret.zip")));
        // Depth 1 (`photo.jpg`) and Depth 2 (`manual.pdf`, `clip.mp4`) must be found!
        assert!(urls.iter().any(|u| u.ends_with("photo.jpg")));
        assert!(urls.iter().any(|u| u.ends_with("manual.pdf")));
        assert!(urls.iter().any(|u| u.ends_with("clip.mp4")));
    }

    #[test]
    fn idm_ef2_and_json_importers_extract_urls() {
        let ef2 = "<\r\nhttps://example.com/file1.zip\r\nreferer: https://example.com\r\n>\r\n<\r\nhttps://example.com/file2.iso\r\n>";
        let parsed = parse_external_import_urls("ef2", ef2).unwrap();
        assert_eq!(parsed.len(), 2);
    }
}
