//! Post-download pipeline: Windows Defender / custom antivirus scanning,
//! archive extraction (`zip`, `7z`, `rar` via 7-Zip), template renaming, and file moving.
//! Blueprint §5 & Phase 3.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use chrono::Local;
use fluxa_common::{FluxaError, FluxaResult, PostDownloadAction};
use fluxa_media::resolve_sidecar_binary;
use tokio::process::Command;
use url::Url;

/// Recorded launch invocation target for dry-run or unit test assertions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OsLaunchTarget {
    OpenFile(PathBuf),
    OpenFolder { path: PathBuf, select: bool },
}

static TEST_LAUNCH_RECORDER: Mutex<Option<Vec<OsLaunchTarget>>> = Mutex::new(None);
static TEST_LAUNCHER_ENABLED: AtomicBool = AtomicBool::new(cfg!(test));
static TEST_LAUNCHER_TEST_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> =
    std::sync::OnceLock::new();

/// RAII guard that serializes tests using `TEST_LAUNCH_RECORDER` so parallel `tokio::test`s
/// never race on global recording state or pop real OS windows.
pub struct TestLauncherRecordingGuard {
    _lock: tokio::sync::MutexGuard<'static, ()>,
}

impl TestLauncherRecordingGuard {
    /// Clears any previously recorded launches while keeping the exclusive lock held.
    pub fn reset(&self) {
        enable_test_launcher_recording();
    }
}

impl Drop for TestLauncherRecordingGuard {
    fn drop(&mut self) {
        disable_test_launcher_recording();
    }
}

/// Acquires exclusive ownership of `TEST_LAUNCH_RECORDER` and starts recording OS launches.
pub async fn lock_test_launcher_recording() -> TestLauncherRecordingGuard {
    let mutex = TEST_LAUNCHER_TEST_LOCK.get_or_init(|| tokio::sync::Mutex::new(()));
    let guard = mutex.lock().await;
    enable_test_launcher_recording();
    TestLauncherRecordingGuard { _lock: guard }
}

/// Enables or disables the test / dry-run launcher mode so tests never pop real OS windows.
pub fn set_test_launcher_enabled(enabled: bool) {
    TEST_LAUNCHER_ENABLED.store(enabled, Ordering::SeqCst);
}

/// Returns whether test launcher mode is active.
pub fn is_test_launcher_enabled() -> bool {
    TEST_LAUNCHER_ENABLED.load(Ordering::SeqCst) || std::env::var("CARGO").is_ok()
}

/// Starts recording OS launch invocations in memory for assertion.
pub fn enable_test_launcher_recording() {
    set_test_launcher_enabled(true);
    let mut guard = TEST_LAUNCH_RECORDER.lock().unwrap();
    *guard = Some(Vec::new());
}

/// Stops recording OS launch invocations and resets state.
pub fn disable_test_launcher_recording() {
    let mut guard = TEST_LAUNCH_RECORDER.lock().unwrap();
    *guard = None;
}

/// Returns any OS launch targets recorded while recording was active.
pub fn get_recorded_launches() -> Option<Vec<OsLaunchTarget>> {
    let guard = TEST_LAUNCH_RECORDER.lock().unwrap();
    guard.clone()
}

/// Normalizes a Windows path for Win32 shell/explorer launches, converting
/// `\\?\UNC\server\share\...` to `\\server\share\...` before stripping `\\?\`.
pub fn normalize_windows_launch_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    let stripped = if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(verbatim) = s.strip_prefix(r"\\?\") {
        verbatim.to_string()
    } else {
        s.into_owned()
    };
    stripped.replace('/', "\\")
}

/// Opens a file with the default system application.
pub async fn open_file(path: &Path) -> FluxaResult<()> {
    if !path.exists() {
        return Err(FluxaError::Io(format!("File does not exist: {}", path.display())));
    }

    if is_test_launcher_enabled() {
        if let Ok(mut recorder) = TEST_LAUNCH_RECORDER.lock() {
            if let Some(launches) = recorder.as_mut() {
                launches.push(OsLaunchTarget::OpenFile(path.to_path_buf()));
            }
        }
        return Ok(());
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let normalized = normalize_windows_launch_path(path);
        let display_path = path.display().to_string();
        tokio::task::spawn_blocking(move || {
            let verb: Vec<u16> = std::ffi::OsStr::new("open")
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let file_wide: Vec<u16> = std::ffi::OsStr::new(&normalized)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();

            let result = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    file_wide.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            let code = result as isize;
            if code <= 32 {
                return Err(FluxaError::Io(format!(
                    "Failed to open file via ShellExecuteW (code {code}): {display_path}"
                )));
            }
            Ok(())
        })
        .await
        .map_err(|e| FluxaError::Io(format!("Open file task panicked: {e}")))?
    }

    #[cfg(not(windows))]
    {
        let cmd = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        Command::new(cmd)
            .arg(path)
            .spawn()
            .map_err(|e| FluxaError::Io(format!("Failed to open file: {e}")))?;
        Ok(())
    }
}

/// Builds the exact raw argument string for Windows `explorer.exe` to select and highlight a file.
///
/// Windows Explorer requires the syntax `/select,"<path>"` where:
/// 1. Path separators must be Windows backslashes (`\`).
/// 2. Verbatim namespace prefixes (`\\?\UNC\` -> `\\`, `\\?\` -> ``) must be stripped.
/// 3. Double quotes enclose ONLY the path string, NEVER the `/select,` prefix.
pub fn build_windows_explorer_select_raw_arg(path: &Path) -> String {
    let normalized = normalize_windows_launch_path(path);
    format!(r#"/select,"{}""#, normalized)
}

/// Opens Windows Explorer (or system file manager) highlighting the target file
/// or displaying the destination directory.
pub async fn open_folder(path: &Path) -> FluxaResult<()> {
    let (target_path, select) = if path.exists() {
        if path.is_file() {
            (path.to_path_buf(), true)
        } else {
            (path.to_path_buf(), false)
        }
    } else if let Some(parent) = path.parent() {
        if parent.exists() && parent.is_dir() {
            (parent.to_path_buf(), false)
        } else {
            return Err(FluxaError::Io(format!(
                "Target file or folder does not exist: {}",
                path.display()
            )));
        }
    } else {
        return Err(FluxaError::Io(format!(
            "Target file or folder does not exist: {}",
            path.display()
        )));
    };

    if is_test_launcher_enabled() {
        if let Ok(mut recorder) = TEST_LAUNCH_RECORDER.lock() {
            if let Some(launches) = recorder.as_mut() {
                launches.push(OsLaunchTarget::OpenFolder {
                    path: target_path,
                    select,
                });
            }
        }
        return Ok(());
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new("explorer");
        if select {
            let raw_arg = build_windows_explorer_select_raw_arg(&target_path);
            cmd.as_std_mut().raw_arg(&raw_arg);
        } else {
            let normalized_dir = normalize_windows_launch_path(&target_path);
            cmd.arg(&normalized_dir);
        }
        cmd.spawn()
            .map_err(|e| FluxaError::Io(format!("Failed to open folder: {e}")))?;
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let cmd = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let mut cmd = Command::new(cmd);
        if select && cfg!(target_os = "macos") {
            cmd.arg("-R");
        }
        cmd.arg(&target_path);
        cmd.spawn()
            .map_err(|e| FluxaError::Io(format!("Failed to open folder: {e}")))?;
        Ok(())
    }
}

/// Runs Windows Defender (`MpCmdRun.exe -Scan -ScanType 3 -File <path>`) or a user-configured
/// antivirus command on the completed file.
pub async fn run_antivirus_scan(file_path: &Path, custom_command: &str) -> FluxaResult<()> {
    let file_str = file_path.to_string_lossy().into_owned();

    if !custom_command.trim().is_empty() {
        let cmd_str = custom_command.trim().replace("{file}", &format!("\"{file_str}\""));
        let mut cmd = Command::new("cmd");
        fluxa_media::configure_no_window(&mut cmd);
        #[cfg(windows)]
        {
            cmd.raw_arg(format!("/C \"{cmd_str}\""));
        }
        #[cfg(not(windows))]
        {
            cmd.args(["/C", &cmd_str]);
        }
        let status = cmd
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
        let mut cmd = Command::new(defender);
        fluxa_media::configure_no_window(&mut cmd);
        let status = cmd
            .args(["-Scan", "-ScanType", "3", "-File", &file_str])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map_err(|e| FluxaError::Io(format!("Windows Defender scan failed: {e}")))?;
        if !status.success() {
            // MpCmdRun exit code 2 indicates a detected threat; other non-zero codes indicate
            // operational errors (e.g. Defender disabled because a third-party AV is active).
            if status.code() == Some(2) {
                return Err(FluxaError::SecurityViolation(
                    "Windows Defender detected a threat in downloaded file".into(),
                ));
            }
            return Err(FluxaError::Io(format!(
                "Windows Defender scan could not complete (exit code {:?}; Defender may be disabled)",
                status.code()
            )));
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
    let mut cmd = Command::new(bin);
    fluxa_media::configure_no_window(&mut cmd);
    let output = cmd
        .args(["x", "-y", &out_arg, &archive_path.to_string_lossy()])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| FluxaError::Io(format!("Failed to launch 7z: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(FluxaError::Protocol(if detail.is_empty() {
            "7z archive extraction failed".into()
        } else {
            format!("7z archive extraction failed: {detail}")
        }));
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
            open_file(file_path).await?;
            Ok(file_path.to_path_buf())
        }
        PostDownloadAction::OpenFolder => {
            open_folder(file_path).await?;
            Ok(file_path.to_path_buf())
        }
        PostDownloadAction::ExtractArchive => {
            let stem = file_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("extracted");
            let parent = file_path.parent().unwrap_or_else(|| Path::new("."));
            let mut dest = parent.join(stem);
            if dest == file_path {
                dest = parent.join(format!("{stem}_extracted"));
            }
            extract_archive_with_7z(file_path, &dest).await?;
            // Return the original archive path so OpenFile/Checksum/Delete continue referencing the file.
            Ok(file_path.to_path_buf())
        }
        PostDownloadAction::MoveTo(target_dir) => {
            let dir = Path::new(target_dir);
            std::fs::create_dir_all(dir)?;
            let orig_name = file_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("download.bin");
            let dest = fluxa_engine::resolve_output_path(
                dir,
                orig_name,
                fluxa_common::ConflictPolicy::Rename,
            )?;
            fluxa_engine::move_file_cross_device(file_path, &dest)?;
            Ok(dest)
        }
        PostDownloadAction::RenameByTemplate(tpl) => {
            let orig_name = file_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("download.bin");
            let new_name = expand_rename_template(tpl, orig_name, source_url, category_id);
            let parent = file_path.parent().unwrap_or_else(|| Path::new("."));
            let target_candidate = parent.join(&new_name);
            if target_candidate == file_path {
                return Ok(file_path.to_path_buf());
            }
            let dest = fluxa_engine::resolve_output_path(
                parent,
                &new_name,
                fluxa_common::ConflictPolicy::Rename,
            )?;
            fluxa_engine::move_file_cross_device(file_path, &dest)?;
            Ok(dest)
        }
        PostDownloadAction::RunCommand(cmd_tpl) => {
            let cmd_line = cmd_tpl
                .trim()
                .replace("{file}", &format!("\"{}\"", file_path.to_string_lossy()));
            let mut cmd = Command::new("cmd");
            fluxa_media::configure_no_window(&mut cmd);
            #[cfg(windows)]
            {
                cmd.raw_arg(format!("/C \"{cmd_line}\""));
            }
            #[cfg(not(windows))]
            {
                cmd.args(["/C", &cmd_line]);
            }
            cmd.spawn()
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

    #[test]
    fn test_windows_explorer_select_raw_arg_formatting() {
        assert_eq!(
            build_windows_explorer_select_raw_arg(Path::new(r"D:\Downloads\file.bin")),
            r#"/select,"D:\Downloads\file.bin""#
        );
        assert_eq!(
            build_windows_explorer_select_raw_arg(Path::new("D:/Downloads/subfolder/archive.zip")),
            r#"/select,"D:\Downloads\subfolder\archive.zip""#
        );
        assert_eq!(
            build_windows_explorer_select_raw_arg(Path::new(r"\\?\D:\Downloads\setup.exe")),
            r#"/select,"D:\Downloads\setup.exe""#
        );
    }
}
