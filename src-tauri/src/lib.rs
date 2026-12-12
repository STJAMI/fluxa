//! Tauri 2 desktop shell for Fluxa Download Manager.
//! Blueprint §2, §3, §7:
//! - Applies Windows 11 Mica vibrancy (with Acrylic fallback) synced to the active theme.
//! - Exposes typed command dispatcher (`fluxa_dispatch`) and forwards batched `CoreEvent`s.
//! - Runs the local Windows Named Pipe server (`\\.\pipe\fluxa-core-ipc`) for `fluxa-host`.
//! - System tray icon with left-click restore, Pause All, Resume All, Show Window, and Exit.
//! - Optional lightweight Windows clipboard URL monitor (zero clipboard lock when unchanged).

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use clap::{Parser, Subcommand};
use fluxa_common::{brand::APP_DISPLAY_NAME, CoreCommand, CoreEvent, ThemeMode};
use fluxa_core::{register_firefox_native_host, CoreManager};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Emitter, Manager, State, Theme, WindowEvent,
};
use tokio::sync::broadcast::error::RecvError;

#[derive(Parser, Debug, Clone)]
#[command(name = "fluxa", version, about = "Fluxa Download Manager")]
pub struct CliArgs {
    /// Start hidden in the system tray (used by Windows autostart & Native Messaging host).
    #[arg(long)]
    pub background: bool,

    /// Optional URL or `fluxa://add?...` deep link passed directly on the command line.
    #[arg(value_name = "URL")]
    pub direct_url: Option<String>,

    #[command(subcommand)]
    pub command: Option<CliSubcommand>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum CliSubcommand {
    /// Add a download from the command line (`fluxa add <url> [--dir <path>] [--name <file>] [--queue]`).
    Add {
        url: String,
        #[arg(long)]
        dir: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        queue: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopLaunchOptions {
    pub background: bool,
    pub direct_url: Option<String>,
    pub add_args: Option<(String, Option<String>, Option<String>, bool)>,
}

impl From<CliArgs> for DesktopLaunchOptions {
    fn from(args: CliArgs) -> Self {
        let add_args = args.command.map(|c| match c {
            CliSubcommand::Add {
                url,
                dir,
                name,
                queue,
            } => (url, dir, name, queue),
        });
        Self {
            background: args.background,
            direct_url: args.direct_url,
            add_args,
        }
    }
}

impl DesktopLaunchOptions {
    /// Parses a forwarded single-instance `argv` slice with the exact same CLI schema as `main()`.
    pub fn from_argv(argv: &[String]) -> Self {
        if let Ok(parsed) = CliArgs::try_parse_from(argv) {
            return Self::from(parsed);
        }
        let background = argv.iter().skip(1).any(|a| a == "--background");
        let direct_url = argv
            .iter()
            .skip(1)
            .find(|a| !a.starts_with('-'))
            .cloned();
        Self {
            background,
            direct_url,
            add_args: None,
        }
    }
}

pub struct AppState {
    pub core: Arc<CoreManager>,
    pub close_to_tray: Arc<AtomicBool>,
    pub clipboard_monitor: Arc<AtomicBool>,
    pub shutting_down: Arc<AtomicBool>,
}

#[tauri::command]
async fn fluxa_dispatch(
    state: State<'_, AppState>,
    command: CoreCommand,
) -> Result<serde_json::Value, String> {
    state
        .core
        .handle_command(command)
        .await
        .map_err(|e| e.to_string())
}

static PICK_FOLDER_OPEN: AtomicBool = AtomicBool::new(false);

struct PickFolderGuard;

impl Drop for PickFolderGuard {
    fn drop(&mut self) {
        PICK_FOLDER_OPEN.store(false, Ordering::SeqCst);
    }
}

#[tauri::command]
async fn pick_folder(
    window: tauri::WebviewWindow,
    initial_dir: Option<String>,
) -> Result<Option<String>, String> {
    if PICK_FOLDER_OPEN
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok(None);
    }
    let _guard = PickFolderGuard;

    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("Select Download Folder")
        .set_parent(&window);
    if let Some(dir) = initial_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    {
        let existing_dir = tokio::task::spawn_blocking(move || {
            let normalized = fluxa_core::normalize_windows_launch_path(std::path::Path::new(&dir));
            let path = std::path::Path::new(&normalized);
            path.ancestors()
                .find(|p| !p.as_os_str().is_empty() && p.is_dir())
                .map(|p| p.to_path_buf())
        })
        .await
        .ok()
        .flatten();
        if let Some(existing_dir) = existing_dir {
            dialog = dialog.set_directory(existing_dir);
        }
    }
    let picked = dialog.pick_folder().await;
    Ok(picked.map(|handle| fluxa_core::normalize_windows_launch_path(handle.path())))
}

async fn dispatch_launch_options(core: Arc<CoreManager>, opts: DesktopLaunchOptions) {
    if let Some((url, dir, name, queue)) = opts.add_args {
        if let Ok(mut req) = fluxa_core::parse_deep_link_or_cli_url(&url) {
            req.dir = dir.or(req.dir);
            req.file_name = name.or(req.file_name);
            if queue {
                req.start_mode = fluxa_common::StartMode::AddToQueue;
            }
            let _ = core.add_download(req).await;
        }
    } else if let Some(raw_url) = opts.direct_url {
        let _ = core.handle_deep_link_or_cli_arg(&raw_url).await;
    }
}

fn apply_window_theme_and_vibrancy(window: &tauri::WebviewWindow, theme: ThemeMode) {
    let tauri_theme = match theme {
        ThemeMode::Dark => Some(Theme::Dark),
        ThemeMode::Light => Some(Theme::Light),
        ThemeMode::System => None,
    };
    let _ = window.set_theme(tauri_theme);

    #[cfg(target_os = "windows")]
    {
        if !is_windows_10_or_newer() {
            // Windows 7 / 8 / 8.1 use an opaque native DWM/Basic frame; skip Mica/Acrylic.
            return;
        }
        let is_dark = match theme {
            ThemeMode::Dark => Some(true),
            ThemeMode::Light => Some(false),
            ThemeMode::System => None,
        };
        if window_vibrancy::apply_mica(window, is_dark).is_err() {
            let tint = match theme {
                ThemeMode::Light => Some((244, 246, 251, 220)),
                ThemeMode::Dark | ThemeMode::System => Some((11, 13, 20, 210)),
            };
            let _ = window_vibrancy::apply_acrylic(window, tint);
        }
    }
}

/// Returns `(major, minor, build)` via `ntdll!RtlGetVersion` (accurate on Windows 7–11).
#[cfg(target_os = "windows")]
pub fn windows_os_version() -> (u32, u32, u32) {
    use std::sync::OnceLock;

    #[repr(C)]
    #[allow(non_snake_case)]
    struct RtlOsVersionInfoW {
        dwOSVersionInfoSize: u32,
        dwMajorVersion: u32,
        dwMinorVersion: u32,
        dwBuildNumber: u32,
        dwPlatformId: u32,
        szCSDVersion: [u16; 128],
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(lpVersionInformation: *mut RtlOsVersionInfoW) -> i32;
    }

    static VERSION: OnceLock<(u32, u32, u32)> = OnceLock::new();
    *VERSION.get_or_init(|| unsafe {
        let mut info: RtlOsVersionInfoW = std::mem::zeroed();
        info.dwOSVersionInfoSize = std::mem::size_of::<RtlOsVersionInfoW>() as u32;
        if RtlGetVersion(&mut info) == 0 {
            (info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber)
        } else {
            (10, 0, 0)
        }
    })
}

#[cfg(not(target_os = "windows"))]
pub fn windows_os_version() -> (u32, u32, u32) {
    (10, 0, 0)
}

pub fn is_windows_10_or_newer() -> bool {
    windows_os_version().0 >= 10
}

pub fn current_arch_label() -> &'static str {
    if cfg!(target_arch = "x86") {
        "x86 (32-bit)"
    } else if cfg!(target_arch = "aarch64") {
        "ARM64"
    } else {
        "x64 (64-bit)"
    }
}

/// Formats a user-friendly startup error message when WebView2 Runtime is missing or fails to start.
pub fn format_webview2_missing_message(
    major: u32,
    minor: u32,
    arch: &str,
    err_detail: &str,
) -> String {
    if major < 10 {
        format!(
            "Fluxa could not initialize Microsoft Edge WebView2 on Windows {major}.{minor} ({arch}).\n\n\
            Windows 7 SP1 and Windows 8/8.1 require Microsoft Edge WebView2 Runtime v109.0.1518.140 ({arch}).\n\n\
            Download the official Microsoft Update Catalog package:\n\
            https://www.catalog.update.microsoft.com/Search.aspx?q=109.0.1518.140\n\n\
            Technical details: {err_detail}"
        )
    } else {
        format!(
            "Fluxa could not initialize Microsoft Edge WebView2 ({arch}).\n\n\
            Please install the Microsoft Edge WebView2 Evergreen Runtime:\n\
            https://developer.microsoft.com/microsoft-edge/webview2/\n\n\
            Technical details: {err_detail}"
        )
    }
}

fn restore_and_focus_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Syncs `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Fluxa` when running installed
/// (non-portable) mode so "Launch at Windows login (start in tray)" works cleanly.
pub fn sync_windows_autostart(enabled: bool, portable_mode: bool) {
    if portable_mode {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let run_subkey = r"Software\Microsoft\Windows\CurrentVersion\Run";
        if enabled {
            if let Ok(exe) = std::env::current_exe() {
                let exe_norm = fluxa_core::normalize_windows_launch_path(&exe);
                let cmd_val = format!("\"{exe_norm}\" --background");
                if let Ok((key, _)) = hkcu.create_subkey(run_subkey) {
                    if let Err(e) = key.set_value("Fluxa", &cmd_val) {
                        fluxa_core::log_warn!("Failed to write HKCU Run autostart key: {e}");
                    }
                }
            }
        } else if let Ok(key) = hkcu.open_subkey_with_flags(run_subkey, winreg::enums::KEY_SET_VALUE)
        {
            let _ = key.delete_value("Fluxa");
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enabled;
    }
}

/// Validates whether a single-line clipboard snippet is a downloadable HTTP/HTTPS/FTP/Magnet URL.
pub fn extract_downloadable_clipboard_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 || trimmed.contains(['\r', '\n']) {
        return None;
    }
    if trimmed.to_ascii_lowercase().starts_with("magnet:?")
        && trimmed.to_ascii_lowercase().contains("xt=urn:")
    {
        return Some(trimmed.to_string());
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    if matches!(parsed.scheme(), "http" | "https" | "ftp") && parsed.host_str().is_some() {
        Some(trimmed.to_string())
    } else {
        None
    }
}

#[cfg(target_os = "windows")]
fn read_windows_clipboard_sequence() -> u32 {
    unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

#[cfg(target_os = "windows")]
fn read_windows_clipboard_text(max_chars: usize) -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, OpenClipboard,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;

    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let result = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle.is_null() {
                return None;
            }
            let ptr = GlobalLock(handle) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < max_chars && *ptr.add(len) != 0 {
                len += 1;
            }
            let text = if len == max_chars && *ptr.add(len) != 0 {
                // Exceeds max_chars cap — skip large text blobs
                None
            } else {
                Some(String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len)))
            };
            GlobalUnlock(handle);
            text
        })();
        CloseClipboard();
        result
    }
}

fn spawn_clipboard_monitor(core: Arc<CoreManager>, enabled_flag: Arc<AtomicBool>) {
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn(async move {
            let mut last_seq = read_windows_clipboard_sequence();
            let mut last_seen_url = String::new();
            loop {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                if !enabled_flag.load(Ordering::Relaxed) {
                    last_seq = read_windows_clipboard_sequence();
                    continue;
                }
                let seq = read_windows_clipboard_sequence();
                if seq == 0 || seq == last_seq {
                    continue;
                }
                last_seq = seq;
                if let Some(raw_text) = read_windows_clipboard_text(4096) {
                    if let Some(url) = extract_downloadable_clipboard_url(&raw_text) {
                        if url != last_seen_url {
                            last_seen_url = url.clone();
                            core.emit(CoreEvent::ClipboardUrlDetected { url });
                        }
                    }
                }
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (core, enabled_flag);
    }
}

async fn graceful_shutdown_and_exit(core: Arc<CoreManager>, app_handle: tauri::AppHandle) {
    let _ = tokio::time::timeout(
        Duration::from_millis(1500),
        core.handle_command(CoreCommand::PauseAll),
    )
    .await;
    core.get_power_controller().set_prevent_sleep(false);
    app_handle.exit(0);
}

#[cfg(target_os = "windows")]
pub fn show_native_error_dialog(title: &str, message: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    let wide_title: Vec<u16> = OsStr::new(title)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let wide_msg: Vec<u16> = OsStr::new(message)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    extern "system" {
        fn MessageBoxW(
            hwnd: *mut std::ffi::c_void,
            lpText: *const u16,
            lpCaption: *const u16,
            uType: u32,
        ) -> i32;
    }
    const MB_OK: u32 = 0x00000000;
    const MB_ICONERROR: u32 = 0x00000010;
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide_msg.as_ptr(),
            wide_title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(target_os = "windows"))]
pub fn show_native_error_dialog(title: &str, message: &str) {
    eprintln!("{title}: {message}");
}

pub fn run_desktop_app(opts: DesktopLaunchOptions) {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            let parsed_opts = DesktopLaunchOptions::from_argv(&argv);
            if !parsed_opts.background {
                restore_and_focus_window(app);
            }
            if let Some(state) = app.try_state::<AppState>() {
                let core = Arc::clone(&state.core);
                tauri::async_runtime::spawn(async move {
                    dispatch_launch_options(core, parsed_opts).await;
                });
            }
        }))
        .setup(move |app| {
            let core = match CoreManager::open_default() {
                Ok(c) => c,
                Err(e) => {
                    fluxa_core::log_error!("Fatal startup error initializing Fluxa storage: {e}");
                    show_native_error_dialog(
                        "Fluxa Startup Error",
                        &format!(
                            "Failed to initialize Fluxa storage:\n\n{e}\n\nPlease check your configuration or logs."
                        ),
                    );
                    std::process::exit(1);
                }
            };

            let settings = core.db.load_settings().unwrap_or_else(|err| {
                fluxa_core::log_warn!(
                    "Failed to load settings from DB: {err}; falling back to seeded defaults"
                );
                fluxa_core::StorageDb::default_settings()
            });

            let close_to_tray = Arc::new(AtomicBool::new(settings.close_to_tray));
            let clipboard_monitor = Arc::new(AtomicBool::new(settings.clipboard_monitor));
            let shutting_down = Arc::new(AtomicBool::new(false));

            app.manage(AppState {
                core: Arc::clone(&core),
                close_to_tray: Arc::clone(&close_to_tray),
                clipboard_monitor: Arc::clone(&clipboard_monitor),
                shutting_down: Arc::clone(&shutting_down),
            });

            // Sync autostart registry entry in installed mode if configured
            sync_windows_autostart(settings.start_minimized, core.portable_mode);

            // Only auto-register Firefox Native Messaging Host in HKCU when NOT running in
            // portable mode and `fluxa-host.exe` sits beside `fluxa.exe`.
            if !core.portable_mode {
                let (host_exe, manifest_path) = core.resolve_native_host_paths();
                if host_exe.is_file() {
                    let _ = register_firefox_native_host(&host_exe, &manifest_path);
                }
            }

            // Build main window with initial visibility set BEFORE `.build()` (zero startup flash).
            // Manual launches without `--background` open visibly; `--background` (autostart/host) stays in tray.
            let start_hidden = opts.background;
            let window = if let Some(existing) = app.get_webview_window("main") {
                if start_hidden {
                    let _ = existing.hide();
                }
                existing
            } else {
                let win_cfg = app
                    .config()
                    .app
                    .windows
                    .iter()
                    .find(|w| w.label == "main")
                    .cloned();
                let mut win_builder = if let Some(ref cfg) = win_cfg {
                    tauri::WebviewWindowBuilder::from_config(app.handle(), cfg)?
                } else {
                    tauri::WebviewWindowBuilder::new(
                        app.handle(),
                        "main",
                        tauri::WebviewUrl::default(),
                    )
                };
                win_builder = win_builder.visible(!start_hidden);
                #[cfg(target_os = "windows")]
                if !is_windows_10_or_newer() {
                    // Transparent WebView2 surfaces are unsupported on Windows 7/8.1; use a crisp opaque frame.
                    win_builder = win_builder.transparent(false);
                }
                if core.portable_mode {
                    let wv2_dir = core.data_dir.join("webview2");
                    let _ = std::fs::create_dir_all(&wv2_dir);
                    win_builder = win_builder.data_directory(wv2_dir);
                }
                match win_builder.build() {
                    Ok(w) => w,
                    Err(e) => {
                        let (major, minor, _build) = windows_os_version();
                        let detail = e.to_string();
                        fluxa_core::log_error!(
                            "Failed to create main WebView2 window on Windows {major}.{minor}: {detail}"
                        );
                        let msg = format_webview2_missing_message(
                            major,
                            minor,
                            current_arch_label(),
                            &detail,
                        );
                        show_native_error_dialog("Fluxa — WebView2 Runtime Required", &msg);
                        std::process::exit(1);
                    }
                }
            };

            apply_window_theme_and_vibrancy(&window, settings.theme);

            // Subscribe BEFORE starting the event loop or dispatching CLI/deep-link arguments so
            // zero cold-start focus or capture events are ever dropped.
            let mut focus_rx = core.subscribe_window_focus();
            let mut event_rx = core.subscribe_events();

            let app_handle_focus = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match focus_rx.recv().await {
                        Ok(()) => restore_and_focus_window(&app_handle_focus),
                        Err(RecvError::Lagged(n)) => {
                            fluxa_core::log_warn!(
                                "Focus event forwarder lagged by {n} messages; restoring window"
                            );
                            restore_and_focus_window(&app_handle_focus);
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            let app_handle_ev = app.handle().clone();
            let close_flag_ev = Arc::clone(&close_to_tray);
            let clip_flag_ev = Arc::clone(&clipboard_monitor);
            let portable_ev = core.portable_mode;
            tauri::async_runtime::spawn(async move {
                loop {
                    match event_rx.recv().await {
                        Ok(ev) => {
                            match &ev {
                                CoreEvent::BrowserCaptureRequested(_) => {
                                    restore_and_focus_window(&app_handle_ev);
                                }
                                CoreEvent::SettingsUpdated(updated) => {
                                    close_flag_ev.store(updated.close_to_tray, Ordering::Relaxed);
                                    clip_flag_ev
                                        .store(updated.clipboard_monitor, Ordering::Relaxed);
                                    sync_windows_autostart(updated.start_minimized, portable_ev);
                                    if let Some(w) = app_handle_ev.get_webview_window("main") {
                                        apply_window_theme_and_vibrancy(&w, updated.theme);
                                    }
                                }
                                _ => {}
                            }
                            if let Err(e) = app_handle_ev.emit("fluxa://core-event", &ev) {
                                fluxa_core::log_error!(
                                    "Failed to emit core-event to WebView: {e}"
                                );
                            }
                        }
                        Err(RecvError::Lagged(skipped)) => {
                            fluxa_core::log_warn!(
                                "CoreEvent forwarder lagged by {skipped} messages; continuing"
                            );
                            continue;
                        }
                        Err(RecvError::Closed) => break,
                    }
                }
            });

            // Start background event loop (progress batcher, scheduler, named pipe IPC) AFTER subscribers exist
            let core_emitter = Arc::clone(&core);
            tauri::async_runtime::spawn(async move {
                core_emitter.start_event_loop();
            });

            // Start lightweight clipboard URL monitor (zero-lock polling when enabled)
            spawn_clipboard_monitor(Arc::clone(&core), Arc::clone(&clipboard_monitor));

            // Dispatch initial CLI / deep-link arguments AFTER subscribers are ready
            let core_cli = Arc::clone(&core);
            let opts_clone = opts.clone();
            tauri::async_runtime::spawn(async move {
                dispatch_launch_options(core_cli, opts_clone).await;
            });

            // Build system tray icon & menu
            let show_i = MenuItem::with_id(app, "show", "Open Fluxa", true, None::<&str>)?;
            let pause_all_i =
                MenuItem::with_id(app, "pause_all", "Pause All Downloads", true, None::<&str>)?;
            let resume_all_i =
                MenuItem::with_id(app, "resume_all", "Resume All Downloads", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let quit_i = MenuItem::with_id(app, "quit", "Exit Fluxa", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[&show_i, &pause_all_i, &resume_all_i, &sep, &quit_i],
            )?;

            let core_tray = Arc::clone(&core);
            let shutdown_tray = Arc::clone(&shutting_down);
            let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))
                .ok()
                .or_else(|| app.default_window_icon().cloned());
            let mut tray_builder = TrayIconBuilder::new()
                .tooltip(APP_DISPLAY_NAME)
                .menu(&menu)
                .show_menu_on_left_click(false);
            if let Some(icon) = tray_icon {
                tray_builder = tray_builder.icon(icon);
            }
            let _tray = tray_builder
                .on_tray_icon_event(|tray, event| match event {
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                    | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    } => {
                        restore_and_focus_window(tray.app_handle());
                    }
                    _ => {}
                })
                .on_menu_event(move |app_handle, event| match event.id.as_ref() {
                    "show" => {
                        restore_and_focus_window(app_handle);
                    }
                    "pause_all" => {
                        let c = Arc::clone(&core_tray);
                        tauri::async_runtime::spawn(async move {
                            let _ = c.handle_command(CoreCommand::PauseAll).await;
                        });
                    }
                    "resume_all" => {
                        let c = Arc::clone(&core_tray);
                        tauri::async_runtime::spawn(async move {
                            let _ = c.handle_command(CoreCommand::ResumeAll).await;
                        });
                    }
                    "quit" if !shutdown_tray.swap(true, Ordering::SeqCst) => {
                        let c = Arc::clone(&core_tray);
                        let ah = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            graceful_shutdown_and_exit(c, ah).await;
                        });
                    }
                    _ => {}
                })
                .build(app)?;

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                if state.close_to_tray.load(Ordering::Relaxed) {
                    api.prevent_close();
                    let _ = window.hide();
                } else if !state.shutting_down.swap(true, Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                    let c = Arc::clone(&state.core);
                    let ah = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        graceful_shutdown_and_exit(c, ah).await;
                    });
                }
            }
        })
        .invoke_handler(tauri::generate_handler![fluxa_dispatch, pick_folder])
        .run(tauri::generate_context!())
        .expect("error while running Fluxa Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn cli_single_instance_argv_parses_add_subcommand_and_flags() {
        let argv = vec![
            "fluxa.exe".into(),
            "add".into(),
            "https://example.com/file.iso".into(),
            "--dir".into(),
            r"C:\Downloads".into(),
            "--name".into(),
            "custom.iso".into(),
            "--queue".into(),
        ];
        let opts = DesktopLaunchOptions::from_argv(&argv);
        assert!(!opts.background);
        assert_eq!(opts.direct_url, None);
        assert_eq!(
            opts.add_args,
            Some((
                "https://example.com/file.iso".into(),
                Some(r"C:\Downloads".into()),
                Some("custom.iso".into()),
                true,
            ))
        );
    }

    #[test]
    fn clipboard_url_filter_accepts_downloadable_and_rejects_multiline_or_scripts() {
        assert_eq!(
            extract_downloadable_clipboard_url("  https://example.com/archive.zip  ").as_deref(),
            Some("https://example.com/archive.zip")
        );
        assert_eq!(
            extract_downloadable_clipboard_url("ftp://files.example.org/pub/pkg.tar.gz").as_deref(),
            Some("ftp://files.example.org/pub/pkg.tar.gz")
        );
        assert!(extract_downloadable_clipboard_url("magnet:?xt=urn:btih:0123456789abcdef").is_some());
        assert!(extract_downloadable_clipboard_url("javascript:alert(1)").is_none());
        assert!(extract_downloadable_clipboard_url("https://example.com/a\nhttps://example.com/b").is_none());
        assert!(extract_downloadable_clipboard_url("not a url").is_none());
    }

    #[test]
    fn test_tray_image_and_icon_ico_dimensions_and_frames() {
        let tray_bytes = include_bytes!("../icons/tray.png");
        let ico_bytes = include_bytes!("../icons/icon.ico");

        let img = tauri::image::Image::from_bytes(tray_bytes).expect("load tray.png");
        assert!(img.width() > 0 && img.height() > 0);
        let total_pixels = (img.width() * img.height()) as usize;
        assert_eq!(img.rgba().len(), total_pixels * 4);

        let opaque_count = img
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count();
        let opaque_ratio = opaque_count as f64 / total_pixels as f64;
        assert!(
            opaque_ratio >= 0.10,
            "tray icon must have >= 10% opaque pixels, got {:.1}%",
            opaque_ratio * 100.0
        );

        let count = u16::from_le_bytes(ico_bytes[4..6].try_into().unwrap()) as usize;
        assert!(count >= 6, "icon.ico must contain at least 6 frames");
        let mut frame_sizes = HashSet::new();
        for i in 0..count {
            let entry = &ico_bytes[6 + i * 16..6 + (i + 1) * 16];
            let w = match entry[0] {
                0 => 256,
                n => n as u32,
            };
            frame_sizes.insert(w);
        }
        for required in [16, 20, 24, 32, 48, 256] {
            assert!(
                frame_sizes.contains(&required),
                "icon.ico missing required frame size {}px; found {:?}",
                required,
                frame_sizes
            );
        }
    }

    #[test]
    fn windows_os_version_and_webview2_dialog_messages_cover_win7_and_win10_plus() {
        let (major, _minor, _build) = windows_os_version();
        assert!(major >= 6, "Windows NT major version must be >= 6, got {major}");

        let win7_msg = format_webview2_missing_message(6, 1, "x86 (32-bit)", "WebView2 not found");
        assert!(win7_msg.contains("109.0.1518.140"));
        assert!(win7_msg.contains("x86 (32-bit)"));
        assert!(win7_msg.contains("catalog.update.microsoft.com"));

        let win11_msg = format_webview2_missing_message(10, 0, "x64 (64-bit)", "WebView2 not found");
        assert!(win11_msg.contains("Evergreen"));
        assert!(win11_msg.contains("developer.microsoft.com/microsoft-edge/webview2"));
    }

    #[cfg(all(windows, target_env = "msvc"))]
    #[test]
    fn pe_audit_confirms_desktop_binary_has_zero_win8_or_dynamic_crt_imports() {
        let exe = std::env::current_exe().unwrap();
        let info = fluxa_common::pe_audit::parse_pe_file(&exe).unwrap();
        #[cfg(target_arch = "x86_64")]
        let expected_machine = fluxa_common::pe_audit::IMAGE_FILE_MACHINE_AMD64;
        #[cfg(target_arch = "x86")]
        let expected_machine = fluxa_common::pe_audit::IMAGE_FILE_MACHINE_I386;

        let violations =
            fluxa_common::pe_audit::audit_win7_compatibility(&info, Some(expected_machine), None);
        assert!(
            violations.is_empty(),
            "Windows 7 PE audit violations in desktop binary {}: {violations:?}",
            exe.display()
        );
    }
}
