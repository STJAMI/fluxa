//! Post-download pipeline: Windows Defender / custom antivirus scanning,
//! archive extraction (`zip`, `7z`, `rar` via 7-Zip), template renaming, and file moving.
//! Blueprint §5 & Phase 3.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use chrono::Local;
use fluxa_common::{FluxaError, FluxaResult, PostDownloadAction};
use fluxa_media::resolve_sidecar_binary;
use tokio::process::Command;
use url::Url;

/// Runs Windows Defender (`MpCmdRun.exe -Scan -ScanType 3 -File <path>`) or a user-configured
/// antivirus command on the completed file.
pub async fn run_antivirus_scan(file_path: &Path, custom_command: &str) -> FluxaResult<()> {
    let file_str = file_path.to_string_lossy().into_owned();

    if !custom_command.trim().is_empty() {
        let cmd_str = custom_command.replace("{file}", &format!("\"{file_str}\""));
        let status = Command::new("cmd")
            .args(["/C", &cmd_str])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map_err(|e| FluxaError::Io(format!("Antivirus command failed: {e}")))?;
        if !status.success() {
            return Err(FluxaError::SecurityViolation(
                "Antivirus scan flagged or rejected downloaded file".into(),
            ));
        }
        return Ok(());
    }

    let defender = PathBuf::from(r"C:\Program Files\Windows Defender\MpCmdRun.exe");
    if defender.exists() {
        let status = Command::new(defender)
            .args(["-Scan", "-ScanType", "3", "-File", &file_str])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map_err(|e| FluxaError::Io(format!("Windows Defender scan failed: {e}")))?;
        if !status.success() {
            return Err(FluxaError::SecurityViolation(
                "Windows Defender detected a threat in downloaded file".into(),
            ));
        }
    }
    Ok(())
}

/// Expands a rename template (`{name}`, `{ext}`, `{date}`, `{domain}`, `{category}`) into a sanitized filename.
pub fn expand_rename_template(
    template: &str,
    original_filename: &str,
    source_url: &str,
    category_id: &str,
) -> String {
    let (stem, ext) = match original_filename.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, e),
        _ => (original_filename, ""),
    };
    let domain = Url::parse(source_url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
        .unwrap_or_else(|| "unknown".into());
    let date_str = Local::now().format("%Y-%m-%d").to_string();

    let expanded = template
        .replace("{name}", stem)
        .replace("{ext}", ext)
        .replace("{date}", &date_str)
        .replace("{domain}", &domain)
        .replace("{category}", category_id);

    fluxa_engine::sanitize_windows_filename(&expanded)
}

/// Extracts an archive (`.zip`, `.7z`, `.rar`, `.tar`, `.gz`) using bundled `7z.exe`.
pub async fn extract_archive_with_7z(archive_path: &Path, dest_dir: &Path) -> FluxaResult<()> {
    std::fs::create_dir_all(dest_dir)?;
    let bin = resolve_sidecar_binary("7z");
    let out_arg = format!("-o{}", dest_dir.to_string_lossy());
    let status = Command::new(bin)
        .args(["x", "-y", &out_arg, &archive_path.to_string_lossy()])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .status()
        .await
        .map_err(|e| FluxaError::Io(format!("Failed to launch 7z: {e}")))?;

    if !status.success() {
        return Err(FluxaError::Protocol("7z archive extraction failed".into()));
    }
    Ok(())
}

/// Executes the configured `PostDownloadAction` after a download finishes.
pub async fn execute_post_download_action(
    action: &PostDownloadAction,
    file_path: &Path,
    source_url: &str,
    category_id: &str,
) -> FluxaResult<PathBuf> {
    match action {
        PostDownloadAction::None => Ok(file_path.to_path_buf()),
        PostDownloadAction::OpenFile => {
            #[cfg(windows)]
            {
                let _ = Command::new("explorer")
                    .arg(file_path.as_os_str())
                    .spawn();
            }
            Ok(file_path.to_path_buf())
        }
        PostDownloadAction::OpenFolder => {
            #[cfg(windows)]
            {
                let _ = Command::new("explorer")
                    .arg(format!("/select,{}", file_path.to_string_lossy()))
                    .spawn();
            }
            Ok(file_path.to_path_buf())
        }
        PostDownloadAction::ExtractArchive => {
            let stem = file_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("extracted");
            let dest = file_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(stem);
            extract_archive_with_7z(file_path, &dest).await?;
            Ok(dest)
        }
        PostDownloadAction::MoveTo(target_dir) => {
            let dir = Path::new(target_dir);
            std::fs::create_dir_all(dir)?;
            let dest = dir.join(
                file_path
                    .file_name()
                    .unwrap_or_else(|| std::ffi::OsStr::new("download.bin")),
            );
            std::fs::rename(file_path, &dest)?;
            Ok(dest)
        }
        PostDownloadAction::RenameByTemplate(tpl) => {
            let orig_name = file_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("download.bin");
            let new_name = expand_rename_template(tpl, orig_name, source_url, category_id);
            let dest = file_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(new_name);
            std::fs::rename(file_path, &dest)?;
            Ok(dest)
        }
        PostDownloadAction::RunCommand(cmd_tpl) => {
            let cmd_line =
                cmd_tpl.replace("{file}", &format!("\"{}\"", file_path.to_string_lossy()));
            Command::new("cmd")
                .args(["/C", &cmd_line])
                .spawn()
                .map_err(|e| FluxaError::Io(e.to_string()))?;
            Ok(file_path.to_path_buf())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_template_expands_tokens_cleanly() {
        let name = expand_rename_template(
            "[{domain}] {name}_{category}.{ext}",
            "installer.exe",
            "https://releases.mozilla.org/pub/installer.exe",
            "programs",
        );
        assert_eq!(name, "[releases.mozilla.org] installer_programs.exe");
    }
}
