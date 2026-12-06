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
    build_http_client_with_redirect_policy, filename_from_url, parse_metalink_xml, probe_url,
    HttpClientOptions,
};
use glob::Pattern;
use regex::Regex;
use serde::{Deserialize, Serialize};
use url::Url;

/// Expands one or more bracketed batch patterns such as `https://example.com/s[01-02]/ep[01-05].mp4`
/// or `https://example.com/part_[a-d].zip` into concrete URLs (Blueprint §5 & Phase 7), capped at 10,000 URLs.
pub fn expand_batch_pattern(pattern: &str) -> FluxaResult<Vec<String>> {
    const MAX_EXPANDED_URLS: usize = 10_000;
    let re = Regex::new(r"\[([0-9]+)-([0-9]+)\]|\[([a-zA-Z])-([a-zA-Z])\]")
        .map_err(|e| FluxaError::Protocol(e.to_string()))?;

    let mut current = vec![pattern.trim().to_string()];
    let mut iterations = 0usize;

    while iterations < 16 {
        let mut expanded_any = false;
        let mut next = Vec::new();
        for item in &current {
            let Some(caps) = re.captures(item) else {
                next.push(item.clone());
                continue;
            };
            expanded_any = true;
            let full_match = caps.get(0).unwrap();
            let prefix = &item[..full_match.start()];
            let suffix = &item[full_match.end()..];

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
                if end_n < start_n || (end_n - start_n) > MAX_EXPANDED_URLS as u64 {
                    return Err(FluxaError::InvalidUrl(
                        "Numeric batch range must be ascending and <= 10,000 items".into(),
                    ));
                }
                for n in start_n..=end_n {
                    if next.len() >= MAX_EXPANDED_URLS {
                        return Err(FluxaError::InvalidUrl(
                            "Expanded batch pattern exceeds 10,000 URLs limit".into(),
                        ));
                    }
                    let formatted = format!("{n:0>width$}");
                    next.push(format!("{prefix}{formatted}{suffix}"));
                }
            } else if let (Some(start_c), Some(end_c)) = (caps.get(3), caps.get(4)) {
                let sc = start_c.as_str().chars().next().unwrap();
                let ec = end_c.as_str().chars().next().unwrap();
                let same_case = (sc.is_ascii_lowercase() && ec.is_ascii_lowercase())
                    || (sc.is_ascii_uppercase() && ec.is_ascii_uppercase());
                if !same_case || (ec as u32) < (sc as u32) {
                    return Err(FluxaError::InvalidUrl(
                        "Character batch range must be ascending and use matching case (a-z or A-Z)".into(),
                    ));
                }
                for code in (sc as u8)..=(ec as u8) {
                    if next.len() >= MAX_EXPANDED_URLS {
                        return Err(FluxaError::InvalidUrl(
                            "Expanded batch pattern exceeds 10,000 URLs limit".into(),
                        ));
                    }
                    next.push(format!("{prefix}{}{suffix}", code as char));
                }
            }
        }
        current = next;
        if !expanded_any {
            break;
        }
        iterations += 1;
    }

    Ok(current)
}

/// Maximum response body bytes read for `robots.txt` or HTML pages in Site Grabber (2 MiB).
pub const MAX_GRABBER_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Returns `true` if `ip` is loopback, private, link-local (including cloud metadata
/// `169.254.169.254`), unspecified, broadcast, multicast, or Carrier-Grade NAT (`100.64.0.0/10`).
pub fn is_disallowed_ssrf_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let octets = v4.octets();
            let is_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || is_cgnat
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_disallowed_ssrf_ip(std::net::IpAddr::V4(mapped_v4));
            }
            let seg0 = v6.segments()[0];
            let is_unique_local = (seg0 & 0xfe00) == 0xfc00;
            let is_link_local = (seg0 & 0xffc0) == 0xfe80;
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_unique_local
                || is_link_local
        }
    }
}

fn is_always_blocked_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_link_local() || v4.is_unspecified() || v4.is_broadcast() || v4.is_multicast()
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_always_blocked_ip(std::net::IpAddr::V4(mapped_v4));
            }
            let seg0 = v6.segments()[0];
            let is_link_local = (seg0 & 0xffc0) == 0xfe80;
            v6.is_unspecified() || v6.is_multicast() || is_link_local
        }
    }
}

fn validate_grabber_url_sync(url: &Url) -> Result<(), &'static str> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Site Grabber only supports http:// and https:// URLs");
    }
    let Some(host) = url.host() else {
        return Err("Site Grabber URL is missing a host");
    };
    match host {
        url::Host::Ipv4(v4) => {
            let ip = std::net::IpAddr::V4(v4);
            if is_always_blocked_ip(ip) {
                return Err("Disallowed link-local, unspecified, or multicast IP address");
            }
            #[cfg(not(test))]
            if is_disallowed_ssrf_ip(ip) {
                return Err("Disallowed loopback or private IP address in Site Grabber");
            }
        }
        url::Host::Ipv6(v6) => {
            let ip = std::net::IpAddr::V6(v6);
            if is_always_blocked_ip(ip) {
                return Err("Disallowed link-local, unspecified, or multicast IPv6 address");
            }
            #[cfg(not(test))]
            if is_disallowed_ssrf_ip(ip) {
                return Err("Disallowed loopback or private IPv6 address in Site Grabber");
            }
        }
        url::Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            if lower.is_empty() {
                return Err("Site Grabber URL host is empty");
            }
            #[cfg(not(test))]
            if lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
            {
                return Err("Disallowed local hostname in Site Grabber");
            }
        }
    }
    Ok(())
}

async fn validate_grabber_url_target(
    url: &Url,
    #[allow(unused_variables)] proxy: Option<&ProxyConfig>,
) -> FluxaResult<()> {
    validate_grabber_url_sync(url).map_err(|msg| FluxaError::SecurityViolation(msg.to_string()))?;

    #[cfg(not(test))]
    {
        let uses_explicit_proxy = matches!(
            proxy.map(|p| &p.kind),
            Some(
                fluxa_common::ProxyKind::Http
                    | fluxa_common::ProxyKind::Https
                    | fluxa_common::ProxyKind::Socks5
            )
        );
        if !uses_explicit_proxy {
            if let Some(url::Host::Domain(domain)) = url.host() {
                let port = url.port_or_known_default().unwrap_or(80);
                if let Ok(addrs) = tokio::net::lookup_host((domain, port)).await {
                    for addr in addrs {
                        if is_disallowed_ssrf_ip(addr.ip()) {
                            return Err(FluxaError::SecurityViolation(format!(
                                "Disallowed private or loopback DNS resolution for host '{domain}'"
                            )));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

async fn read_response_text_capped(
    resp: reqwest::Response,
    max_bytes: usize,
) -> FluxaResult<String> {
    use futures_util::StreamExt;

    let mut buf = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| FluxaError::Network(e.to_string()))?;
        let remaining = max_bytes.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        let take_len = chunk.len().min(remaining);
        buf.extend_from_slice(&chunk[..take_len]);
        if buf.len() >= max_bytes {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Evaluates whether `path` is permitted by `robots.txt` rules for `User-agent: *` (or `Fluxa`),
/// properly handling stacked `User-agent:` group headers and longest-prefix `Allow`/`Disallow` rules.
pub fn is_allowed_by_robots_txt(robots_txt: &str, url_path: &str) -> bool {
    let mut group_matches = false;
    let mut seen_rule_in_group = false;
    // (is_allow, prefix)
    let mut rules: Vec<(bool, String)> = Vec::new();

    for raw_line in robots_txt.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "user-agent" {
                if seen_rule_in_group {
                    group_matches = false;
                    seen_rule_in_group = false;
                }
                let ua_lower = val.to_ascii_lowercase();
                if val == "*" || ua_lower.contains("fluxa") {
                    group_matches = true;
                }
            } else {
                seen_rule_in_group = true;
                if group_matches && !val.is_empty() {
                    if key == "disallow" {
                        rules.push((false, val.to_string()));
                    } else if key == "allow" {
                        rules.push((true, val.to_string()));
                    }
                }
            }
        }
    }

    let mut best_match: Option<(usize, bool)> = None;
    for (is_allow, prefix) in &rules {
        if url_path.starts_with(prefix.as_str()) {
            let len = prefix.len();
            let replace = match best_match {
                None => true,
                Some((best_len, best_allow)) => len > best_len || (len == best_len && *is_allow && !best_allow),
            };
            if replace {
                best_match = Some((len, *is_allow));
            }
        }
    }

    match best_match {
        Some((_, is_allow)) => is_allow,
        None => true,
    }
}

/// Crawls a website up to `req.max_depth` (1..=5) and returns matching downloadable files
/// for the Site Grabber preview tree (Blueprint §10 & Phase 7).
pub async fn crawl_site_grabber(
    req: &SiteGrabberRequest,
    categories: &[Category],
    proxy: Option<&ProxyConfig>,
) -> FluxaResult<Vec<GrabbedFileCandidate>> {
    let mut start_url =
        Url::parse(&req.start_url).map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;
    start_url.set_fragment(None);
    validate_grabber_url_target(&start_url, proxy).await?;

    let start_host = start_url.host_str().unwrap_or("").to_ascii_lowercase();
    let max_depth = req.max_depth.clamp(1, 5);
    let max_files = req.max_files.clamp(1, 2000);

    let same_domain_only = req.same_domain_only;
    let redirect_start_host = start_host.clone();
    let redirect_policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Too many redirects in Site Grabber");
        }
        let next_url = attempt.url();
        if let Err(reason) = validate_grabber_url_sync(next_url) {
            return attempt.error(reason);
        }
        if same_domain_only
            && next_url.host_str().unwrap_or("").to_ascii_lowercase() != redirect_start_host
        {
            return attempt.error("Cross-domain redirect blocked by same_domain_only");
        }
        attempt.follow()
    });

    let client = build_http_client_with_redirect_policy(
        proxy,
        HttpClientOptions {
            timeout: Some(Duration::from_secs(12)),
            ..HttpClientOptions::default()
        },
        Some(redirect_policy),
    )?;

    let robots_txt = if req.respect_robots_txt {
        if let Ok(mut robots_url) = start_url.join("/robots.txt") {
            robots_url.set_fragment(None);
            match client.get(robots_url).send().await {
                Ok(resp) if resp.status().is_success() => {
                    read_response_text_capped(resp, MAX_GRABBER_BODY_BYTES)
                        .await
                        .unwrap_or_default()
                }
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
        if validate_grabber_url_target(&current_url, proxy).await.is_err() {
            continue;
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

        let resp = match client.get(current_url.clone()).send().await {
            Ok(r) => r,
            Err(e) => {
                if depth == 0 {
                    return Err(FluxaError::Network(format!(
                        "Failed to fetch start URL {}: {e}",
                        current_url
                    )));
                }
                continue;
            }
        };
        if !resp.status().is_success() {
            if depth == 0 {
                return Err(FluxaError::HttpStatus {
                    status: resp.status().as_u16(),
                    message: format!("Start URL returned HTTP {}", resp.status()),
                });
            }
            continue;
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let content_len = resp
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());

        if !content_type.contains("text/html") && depth > 0 {
            let link_str = current_url.to_string();
            let file_name = resp
                .headers()
                .get(reqwest::header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok())
                .and_then(fluxa_engine::parse_content_disposition_filename)
                .unwrap_or_else(|| filename_from_url(&link_str));
            let ext = file_name
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            let size_ok = match content_len {
                Some(sz) => {
                    req.min_size_bytes.is_none_or(|min| sz >= min)
                        && req.max_size_bytes.is_none_or(|max| sz <= max)
                }
                None => true,
            };
            if size_ok
                && matches_grabber_filters(
                    &link_str,
                    &ext,
                    &include_globs,
                    &exclude_globs,
                    &req.allowed_extensions,
                )
            {
                let cat_id = match_category_for_extension(&ext, categories);
                candidates.push(GrabbedFileCandidate {
                    url: link_str,
                    file_name,
                    depth,
                    content_type: if content_type.is_empty() {
                        None
                    } else {
                        Some(content_type)
                    },
                    size: content_len,
                    category_id: cat_id,
                    selected: true,
                });
            }
            continue;
        }

        if content_type.contains("text/html") {
            let Ok(html) = read_response_text_capped(resp, MAX_GRABBER_BODY_BYTES).await else {
                continue;
            };
            let links = extract_links_from_html(&current_url, &html);
            for mut link in links {
                link.set_fragment(None);
                let link_str = link.to_string();
                if visited_urls.contains(&link_str) {
                    continue;
                }
                visited_urls.insert(link_str.clone());

                if validate_grabber_url_sync(&link).is_err() {
                    continue;
                }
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
                if let Ok(mut resolved) = base.join(raw) {
                    if resolved.scheme() == "http" || resolved.scheme() == "https" {
                        resolved.set_fragment(None);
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

/// Batch URL link checker (Blueprint §5: "Link checker and a batch URL tester to find dead links")
/// with bounded concurrency (8 concurrent probes) and real HTTP status code reporting.
pub async fn check_links_batch(
    urls: &[String],
    proxy: Option<&ProxyConfig>,
) -> Vec<LinkCheckItem> {
    use futures_util::stream::{self, StreamExt};

    let cleaned: Vec<String> = urls
        .iter()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .collect();
    let proxy_owned = proxy.cloned();

    stream::iter(cleaned)
        .map(move |u| {
            let p_cfg = proxy_owned.clone();
            async move {
                match probe_url(&u, &BTreeMap::new(), None, None, None, p_cfg.as_ref()).await {
                    Ok(p) => LinkCheckItem {
                        url: u,
                        alive: true,
                        status_code: Some(200),
                        file_name: Some(p.file_name),
                        size: p.size,
                        accept_ranges: p.accept_ranges,
                        error: None,
                    },
                    Err(err) => {
                        let status_code = match &err {
                            FluxaError::HttpStatus { status, .. }
                            | FluxaError::LinkExpired { status, .. } => Some(*status),
                            _ => None,
                        };
                        LinkCheckItem {
                            url: u,
                            alive: false,
                            status_code,
                            file_name: None,
                            size: None,
                            accept_ranges: false,
                            error: Some(err.to_string()),
                        }
                    }
                }
            }
        })
        .buffered(8)
        .collect()
        .await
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

fn is_allowed_external_import_url(raw: &str) -> bool {
    let t = raw.trim();
    if !(t.starts_with("http://")
        || t.starts_with("https://")
        || t.starts_with("ftp://")
        || t.starts_with("magnet:"))
    {
        return false;
    }
    if let Ok(parsed) = Url::parse(t) {
        matches!(parsed.scheme(), "http" | "https" | "ftp" | "magnet")
    } else {
        false
    }
}

fn collect_urls_from_json(val: &serde_json::Value, out: &mut Vec<String>) {
    match val {
        serde_json::Value::String(s) => {
            if is_allowed_external_import_url(s) {
                out.push(s.trim().to_string());
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_urls_from_json(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::String(u)) = map.get("url") {
                if is_allowed_external_import_url(u) {
                    out.push(u.trim().to_string());
                }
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
