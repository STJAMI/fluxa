//! Windows Named Pipe IPC (`\\.\pipe\fluxa-core-ipc`), Native Messaging registry installer,
//! CLI argument & `fluxa://` deep-link parser, and weekly GitHub release checker.
//! Blueprint §3, §6, §11, §12.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use fluxa_common::{
    brand::{APP_VERSION, EXTENSION_ID, GITHUB_RELEASES_API, NATIVE_HOST_NAME, URL_SCHEME},
    AddDownloadRequest, FluxaError, FluxaResult, ProxyConfig, StartMode,
};
use fluxa_engine::{build_http_client, HttpClientOptions};
use serde::{Deserialize, Serialize};
use url::Url;

/// Native Messaging host manifest structure required by Firefox under
/// `HKCU\Software\Mozilla\NativeMessagingHosts\com.fluxa.host`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirefoxNativeHostManifest {
    pub name: String,
    pub description: String,
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub allowed_extensions: Vec<String>,
}

impl FirefoxNativeHostManifest {
    pub fn for_binary_path(host_exe_path: &Path) -> Self {
        let clean_path = if cfg!(windows) {
            crate::post_actions::normalize_windows_launch_path(host_exe_path)
        } else {
            host_exe_path.to_string_lossy().into_owned()
        };
        Self {
            name: NATIVE_HOST_NAME.to_string(),
            description: "Fluxa Download Manager Native Messaging Bridge".to_string(),
            path: clean_path,
            kind: "stdio".to_string(),
            allowed_extensions: vec![EXTENSION_ID.to_string()],
        }
    }
}

/// Writes the UTF-8-without-BOM native host JSON manifest to `manifest_path` without modifying
/// the Windows registry.
pub fn write_firefox_native_host_manifest(
    host_exe_path: &Path,
    manifest_path: &Path,
) -> FluxaResult<()> {
    if let Some(parent) = manifest_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let manifest = FirefoxNativeHostManifest::for_binary_path(host_exe_path);
    let json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| FluxaError::Io(e.to_string()))?;
    // UTF-8 explicitly without BOM
    std::fs::write(manifest_path, json.as_bytes())?;
    Ok(())
}

/// Writes the native host JSON manifest to `manifest_path` and registers it in
/// `HKCU\Software\Mozilla\NativeMessagingHosts\com.fluxa.host` (no admin privileges required).
pub fn register_firefox_native_host(
    host_exe_path: &Path,
    manifest_path: &Path,
) -> FluxaResult<()> {
    write_firefox_native_host_manifest(host_exe_path, manifest_path)?;

    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let clean_manifest = crate::post_actions::normalize_windows_launch_path(manifest_path);
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key_path = format!(r"Software\Mozilla\NativeMessagingHosts\{NATIVE_HOST_NAME}");
        let (key, _) = hkcu
            .create_subkey(&key_path)
            .map_err(|e| FluxaError::Io(format!("Registry write failed: {e}")))?;
        key.set_value("", &clean_manifest)
            .map_err(|e| FluxaError::Io(format!("Registry value set failed: {e}")))?;
    }

    Ok(())
}

/// Removes `HKCU\Software\Mozilla\NativeMessagingHosts\com.fluxa.host` and deletes the
/// native messaging manifest file if present.
pub fn unregister_firefox_native_host(manifest_path: &Path) -> FluxaResult<()> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key_path = format!(r"Software\Mozilla\NativeMessagingHosts\{NATIVE_HOST_NAME}");
        let _ = hkcu.delete_subkey_all(&key_path);
    }

    if manifest_path.exists() {
        let _ = std::fs::remove_file(manifest_path);
    }
    if let Some(parent) = manifest_path.parent() {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(())
}

/// Inspects current Firefox native host registration, manifest integrity, and binary existence.
pub fn get_firefox_native_host_status(
    host_exe_path: &Path,
    manifest_path: &Path,
) -> fluxa_common::NativeHostStatus {
    let manifest_exists = manifest_path.exists();
    let host_exists = host_exe_path.exists();

    let mut valid = false;
    let mut registered = false;

    fn norm_win_cmp(p: &Path) -> String {
        let s = crate::post_actions::normalize_windows_launch_path(p);
        let mut s = s.replace('/', "\\");
        while s.ends_with('\\') && s.len() > 3 {
            s.pop();
        }
        #[cfg(windows)]
        {
            s.to_ascii_lowercase()
        }
        #[cfg(not(windows))]
        {
            s
        }
    }

    if manifest_exists {
        if let Ok(bytes) = std::fs::read(manifest_path) {
            // Verify NO UTF-8 BOM, valid manifest structure, and pointing to an existing host binary
            if !bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
                if let Ok(manifest) = serde_json::from_slice::<FirefoxNativeHostManifest>(&bytes) {
                    let manifest_host_path = Path::new(&manifest.path);
                    let host_path_matches = manifest_host_path.exists()
                        && norm_win_cmp(manifest_host_path) == norm_win_cmp(host_exe_path);
                    if manifest.name == NATIVE_HOST_NAME
                        && manifest.allowed_extensions.iter().any(|e| e == EXTENSION_ID)
                        && host_path_matches
                    {
                        valid = true;
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key_path = format!(r"Software\Mozilla\NativeMessagingHosts\{NATIVE_HOST_NAME}");
        if let Ok(key) = hkcu.open_subkey_with_flags(&key_path, KEY_READ) {
            if let Ok(reg_val) = key.get_value::<String, _>("") {
                if norm_win_cmp(Path::new(&reg_val)) == norm_win_cmp(manifest_path) {
                    registered = true;
                }
            }
        }
    }

    #[cfg(not(windows))]
    {
        registered = manifest_exists;
    }

    fluxa_common::NativeHostStatus {
        registered,
        manifest_path: manifest_path.to_string_lossy().into_owned(),
        host_exe_path: host_exe_path.to_string_lossy().into_owned(),
        host_exists,
        valid: valid && registered && host_exists,
    }
}

pub fn resolve_native_host_paths(data_dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let manifest_dir = data_dir.join("native-messaging");
    let manifest_path = manifest_dir.join(format!("{}.json", NATIVE_HOST_NAME));

    let host_exe_path = if let Ok(cur_exe) = std::env::current_exe() {
        if let Some(dir) = cur_exe.parent() {
            let candidate = dir.join("fluxa-host.exe");
            if candidate.exists() {
                candidate
            } else {
                dir.join("fluxa-host.exe")
            }
        } else {
            data_dir.join("fluxa-host.exe")
        }
    } else {
        data_dir.join("fluxa-host.exe")
    };

    (host_exe_path, manifest_path)
}

/// Action resolved from a `fluxa://` deep link or CLI URL argument.
#[derive(Debug, Clone)]
pub enum DeepLinkAction {
    /// `fluxa://open` — bring the main Fluxa window to the foreground without adding a download.
    OpenApp,
    /// `fluxa://add?url=...` — open the Add Download confirmation dialog (`BrowserCaptureRequested`),
    /// never starting silently and never honoring untrusted `?dir=` overrides.
    CaptureDialog(AddDownloadRequest),
    /// Direct CLI URL (`http://`, `https://`, `ftp://`, `magnet:`).
    DirectCliAdd(AddDownloadRequest),
}

fn validate_deep_link_target_url(url_str: &str) -> FluxaResult<String> {
    let trimmed = url_str.trim();
    if trimmed.is_empty() {
        return Err(FluxaError::InvalidUrl(
            "Deep link target URL must not be empty".into(),
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|e| {
        FluxaError::SecurityViolation(format!("Invalid deep link target URL '{trimmed}': {e}"))
    })?;
    match parsed.scheme() {
        "http" | "https" | "ftp" => {
            if parsed.host_str().is_none() {
                return Err(FluxaError::SecurityViolation(format!(
                    "Deep link target URL missing host: '{trimmed}'"
                )));
            }
            Ok(trimmed.to_string())
        }
        "magnet" => Ok(trimmed.to_string()),
        other => Err(FluxaError::SecurityViolation(format!(
            "Disallowed deep link target URL scheme '{other}'; only http, https, ftp, and magnet are permitted"
        ))),
    }
}

/// Parses a `fluxa://open` / `fluxa://add?url=...` deep link or raw CLI URL into a typed `DeepLinkAction`.
pub fn parse_deep_link_action(raw: &str) -> FluxaResult<DeepLinkAction> {
    let trimmed = raw.trim();
    let scheme_prefix = format!("{URL_SCHEME}://");
    if trimmed.to_ascii_lowercase().starts_with(&scheme_prefix) {
        let parsed = Url::parse(trimmed).map_err(|e| FluxaError::InvalidUrl(e.to_string()))?;
        let action_host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        let action_path = parsed.path().trim_matches('/').to_ascii_lowercase();
        let action = if !action_host.is_empty() {
            action_host.as_str()
        } else {
            action_path.as_str()
        };

        if action == "open" {
            return Ok(DeepLinkAction::OpenApp);
        }
        if action != "add" {
            return Err(FluxaError::InvalidUrl(format!(
                "Unsupported fluxa:// deep link action '{action}'"
            )));
        }

        let mut target_url: Option<String> = None;
        let mut file_name: Option<String> = None;
        let mut referer: Option<String> = None;

        for (k, v) in parsed.query_pairs() {
            match k.as_ref() {
                "url" => target_url = Some(v.into_owned()),
                "name" | "filename" => {
                    let candidate = v.trim();
                    if !candidate.is_empty() {
                        file_name = Some(fluxa_engine::sanitize_windows_filename(candidate));
                    }
                }
                // Deliberately ignore untrusted `dir` parameter on `fluxa://add` deep links!
                "dir" => {}
                "referer" => {
                    let ref_trimmed = v.trim();
                    if let Ok(ref_parsed) = Url::parse(ref_trimmed) {
                        if matches!(ref_parsed.scheme(), "http" | "https") {
                            referer = Some(ref_trimmed.to_string());
                        }
                    }
                }
                _ => {}
            }
        }

        let raw_target = target_url
            .ok_or_else(|| FluxaError::InvalidUrl("Deep link missing ?url= parameter".into()))?;
        let url = validate_deep_link_target_url(&raw_target)?;

        return Ok(DeepLinkAction::CaptureDialog(AddDownloadRequest {
            url,
            mirrors: Vec::new(),
            file_name,
            dir: None,
            category_id: None,
            queue_id: None,
            max_connections: None,
            speed_limit_bps: None,
            referer,
            user_agent: None,
            headers: BTreeMap::new(),
            cookies: None,
            auth: None,
            proxy: None,
            ignore_tls_errors: None,
            checksum_algo: None,
            expected_checksum: None,
            conflict_policy: Default::default(),
            start_mode: StartMode::AddToQueue,
            post_action: Default::default(),
            media_type: None,
            media_format_id: None,
            torrent_bytes_b64: None,
            subtitle_langs: None,
            audio_only_format: None,
            selected_file_indices: None,
            sequential_torrent: None,
            tags: Vec::new(),
            notes: None,
            page_url: None,
            known_size: None,
        }));
    }

    if let Ok(validated) = validate_deep_link_target_url(trimmed) {
        return Ok(DeepLinkAction::DirectCliAdd(AddDownloadRequest {
            url: validated,
            mirrors: Vec::new(),
            file_name: None,
            dir: None,
            category_id: None,
            queue_id: None,
            max_connections: None,
            speed_limit_bps: None,
            referer: None,
            user_agent: None,
            headers: BTreeMap::new(),
            cookies: None,
            auth: None,
            proxy: None,
            ignore_tls_errors: None,
            checksum_algo: None,
            expected_checksum: None,
            conflict_policy: Default::default(),
            start_mode: StartMode::StartNow,
            post_action: Default::default(),
            media_type: None,
            media_format_id: None,
            torrent_bytes_b64: None,
            subtitle_langs: None,
            audio_only_format: None,
            selected_file_indices: None,
            sequential_torrent: None,
            tags: Vec::new(),
            notes: None,
            page_url: None,
            known_size: None,
        }));
    }

    Err(FluxaError::InvalidUrl(format!(
        "Unrecognized URL or deep link: {trimmed}"
    )))
}

/// Parses a `fluxa://add?url=...` deep link or CLI URL argument into an `AddDownloadRequest`.
pub fn parse_deep_link_or_cli_url(raw: &str) -> FluxaResult<AddDownloadRequest> {
    match parse_deep_link_action(raw)? {
        DeepLinkAction::OpenApp => Err(FluxaError::InvalidUrl(
            "fluxa://open focuses the desktop window and does not carry a download URL".into(),
        )),
        DeepLinkAction::CaptureDialog(req) | DeepLinkAction::DirectCliAdd(req) => Ok(req),
    }
}

#[derive(Debug, Deserialize)]
struct GithubReleaseDto {
    pub tag_name: String,
    pub html_url: String,
}

/// Queries the GitHub Releases API and returns `Ok(Some((latest_version, html_url)))` if a
/// newer stable tag exists, `Ok(None)` if up-to-date, or `Err` on network/HTTP/parse failure.
/// Never auto-downloads anything (Blueprint §12).
pub async fn check_github_release_if_newer(
    api_url_override: Option<&str>,
    proxy: Option<&ProxyConfig>,
) -> FluxaResult<Option<(String, String)>> {
    let url = api_url_override.unwrap_or(GITHUB_RELEASES_API);
    let ua = format!("Fluxa/{APP_VERSION}");
    let client = build_http_client(
        proxy,
        HttpClientOptions {
            user_agent: Some(&ua),
            timeout: Some(Duration::from_secs(6)),
            ..HttpClientOptions::default()
        },
    )?;

    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| FluxaError::Network(format!("Update check failed: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(FluxaError::HttpStatus {
            status: status.as_u16(),
            message: format!("GitHub Releases API returned HTTP {status}"),
        });
    }
    let dto: GithubReleaseDto = resp
        .json()
        .await
        .map_err(|e| FluxaError::Protocol(format!("Invalid GitHub Releases JSON: {e}")))?;
    let latest_clean = dto.tag_name.trim().trim_start_matches('v').to_string();
    if is_semver_newer(&latest_clean, APP_VERSION) {
        Ok(Some((latest_clean, dto.html_url)))
    } else {
        Ok(None)
    }
}

pub fn is_semver_newer(candidate: &str, current: &str) -> bool {
    let parse_semver = |s: &str| -> Option<((u32, u32, u32), bool, String)> {
        let trimmed = s.trim().trim_start_matches(['v', 'V']);
        let without_build = trimmed.split('+').next().unwrap_or(trimmed);
        let (core, pre) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p.to_string())),
            None => (without_build, None),
        };
        let mut iter = core.split('.');
        let major = iter.next()?.parse::<u32>().ok()?;
        let minor = iter.next().unwrap_or("0").parse::<u32>().ok()?;
        let patch = iter.next().unwrap_or("0").parse::<u32>().ok()?;
        Some(((major, minor, patch), pre.is_none(), pre.unwrap_or_default()))
    };
    let (Some((c_core, c_stable, c_pre)), Some((cur_core, cur_stable, cur_pre))) =
        (parse_semver(candidate), parse_semver(current))
    else {
        return false;
    };
    if c_core != cur_core {
        return c_core > cur_core;
    }
    // Same major.minor.patch: stable release (true) > pre-release (false)
    if c_stable != cur_stable {
        return c_stable && !cur_stable;
    }
    !c_stable && c_pre > cur_pre
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_link_parser_extracts_url_and_options() {
        let req = parse_deep_link_or_cli_url(
            "fluxa://add?url=https%3A%2F%2Fexample.com%2Fvideo.mp4&name=clip.mp4&queue=1",
        )
        .unwrap();
        assert_eq!(req.url, "https://example.com/video.mp4");
        assert_eq!(req.file_name.as_deref(), Some("clip.mp4"));
        assert_eq!(req.start_mode, StartMode::AddToQueue);
    }

    #[test]
    fn semver_comparison_detects_newer_releases() {
        assert!(is_semver_newer("1.1.0", "1.0.0"));
        assert!(!is_semver_newer("1.0.0", "1.0.0"));
        assert!(!is_semver_newer("0.9.9", "1.0.0"));
    }

    #[test]
    fn test_native_host_manifest_generator_no_bom_and_allowed_extensions() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest_path = tmp.path().join("com.fluxa.host.json");
        let host_exe = tmp.path().join("fluxa-host.exe");

        register_firefox_native_host(&host_exe, &manifest_path).unwrap();

        let bytes = std::fs::read(&manifest_path).unwrap();
        // UTF-8 BOM is 0xEF, 0xBB, 0xBF - must NOT be present
        assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]), "Manifest must not contain UTF-8 BOM");

        let content = String::from_utf8(bytes).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(parsed["name"], "com.fluxa.host");
        assert_eq!(parsed["type"], "stdio");
        let extensions = parsed["allowed_extensions"].as_array().expect("allowed_extensions array");
        assert!(
            extensions.iter().any(|e| e.as_str() == Some("fluxa-extension@fluxa.app")),
            "allowed_extensions must contain fluxa-extension@fluxa.app, found: {:?}",
            extensions
        );
    }
}
