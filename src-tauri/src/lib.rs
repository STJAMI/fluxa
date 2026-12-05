//! Tauri 2 desktop shell for Fluxa Download Manager.
//! Blueprint §2, §3, §7:
//! - Applies Windows 11 Mica vibrancy (with Acrylic fallback).
//! - Exposes typed command dispatcher (`fluxa_dispatch`) and forwards batched `CoreEvent`s.
//! - Runs the local Windows Named Pipe server (`\\.\pipe\fluxa-core-ipc`) for `fluxa-host`.
//! - System tray icon with Pause All, Resume All, Speed Limit toggle, Show Window, and Exit.

use std::sync::Arc;

use fluxa_common::{brand::APP_DISPLAY_NAME, CoreCommand, CoreEvent};
use fluxa_core::{register_firefox_native_host, CoreManager};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    Emitter, Manager, State, WindowEvent,
};

pub struct AppState {
    pub core: Arc<CoreManager>,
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

static PICK_FOLDER_OPEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

struct PickFolderGuard;

impl Drop for PickFolderGuard {
    fn drop(&mut self) {
        PICK_FOLDER_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[tauri::command]
async fn pick_folder(
    window: tauri::WebviewWindow,
    initial_dir: Option<String>,
) -> Result<Option<String>, String> {
    if PICK_FOLDER_OPEN
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        )
        .is_err()
    {
        return Ok(None);
    }
    let _guard = PickFolderGuard;

    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("Select Download Folder")
        .set_parent(&window);
    if let Some(dir) = initial_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let normalized = fluxa_core::normalize_windows_launch_path(std::path::Path::new(dir));
        let path = std::path::Path::new(&normalized);
        if let Some(existing_dir) = path
            .ancestors()
            .find(|p| !p.as_os_str().is_empty() && p.is_dir())
        {
            dialog = dialog.set_directory(existing_dir);
        }
    }
    let picked = dialog.pick_folder().await;
    Ok(picked.map(|handle| fluxa_core::normalize_windows_launch_path(handle.path())))
}

#[derive(Clone, Debug, Default)]
pub struct DesktopLaunchOptions {
    pub background: bool,
    pub direct_url: Option<String>,
    pub add_args: Option<(String, Option<String>, Option<String>, bool)>,
}

#[cfg(target_os = "windows")]
pub fn show_native_error_dialog(title: &str, message: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    let wide_title: Vec<u16> = OsStr::new(title).encode_wide().chain(std::iter::once(0)).collect();
    let wide_msg: Vec<u16> = OsStr::new(message).encode_wide().chain(std::iter::once(0)).collect();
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
            let is_background = argv.iter().skip(1).any(|a| a == "--background");
            if !is_background {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            }
            if let Some(state) = app.try_state::<AppState>() {
                let core = Arc::clone(&state.core);
                for arg in argv.into_iter().skip(1) {
                    if !arg.starts_with('-') {
                        let core_dl = Arc::clone(&core);
                        let raw_arg = arg.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = core_dl.handle_deep_link_or_cli_arg(&raw_arg).await;
                        });
                        break;
                    }
                }
            }
        }))
        .setup(move |app| {
            let core = match CoreManager::open_default() {
                Ok(c) => c,
                Err(e) => {
                    fluxa_core::log_error!("Fatal startup error initializing Fluxa storage: {e}");
                    show_native_error_dialog(
                        "Fluxa Startup Error",
                        &format!("Failed to initialize Fluxa storage:\n\n{e}\n\nPlease check your configuration or logs."),
                    );
                    std::process::exit(1);
                }
            };

            // Start background progress batch emitter loop on Tauri's async runtime
            let core_emitter = Arc::clone(&core);
            tauri::async_runtime::spawn(async move {
                core_emitter.start_event_loop();
            });

            app.manage(AppState {
                core: Arc::clone(&core),
            });

            // Only auto-register Firefox Native Messaging Host in HKCU when NOT running in
            // portable mode and `fluxa-host.exe` sits beside `fluxa.exe`.
            if !core.portable_mode {
                let (host_exe, manifest_path) = core.resolve_native_host_paths();
                if host_exe.is_file() {
                    let _ = register_firefox_native_host(&host_exe, &manifest_path);
                }
            }

            // Handle CLI commands if any were provided on first launch
            let core_cli = Arc::clone(&core);
            let opts_clone = opts.clone();
            tauri::async_runtime::spawn(async move {
                if let Some((url, dir, name, queue)) = opts_clone.add_args {
                    if let Ok(mut req) = fluxa_core::parse_deep_link_or_cli_url(&url) {
                        req.dir = dir.or(req.dir);
                        req.file_name = name.or(req.file_name);
                        if queue {
                            req.start_mode = fluxa_common::StartMode::AddToQueue;
                        }
                        let _ = core_cli.add_download(req).await;
                    }
                } else if let Some(raw_url) = opts_clone.direct_url {
                    let _ = core_cli.handle_deep_link_or_cli_arg(&raw_url).await;
                }
            });

            let settings = core.db.load_settings().unwrap_or_else(|err| {
                fluxa_core::log_warn!("Failed to load settings from DB: {err}; falling back to seeded defaults");
                fluxa_core::StorageDb::default_settings()
            });
            let start_minimized = opts.background || settings.start_minimized;

            let window = if let Some(existing) = app.get_webview_window("main") {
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
                if core.portable_mode {
                    let wv2_dir = core.data_dir.join("webview2");
                    let _ = std::fs::create_dir_all(&wv2_dir);
                    win_builder = win_builder.data_directory(wv2_dir);
                }
                win_builder.build()?
            };

            #[cfg(target_os = "windows")]
            {
                if window_vibrancy::apply_mica(&window, None).is_err() {
                    let _ = window_vibrancy::apply_acrylic(&window, Some((11, 13, 20, 210)));
                }
            }
            if start_minimized {
                let _ = window.hide();
            }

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
            let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))
                .ok()
                .or_else(|| app.default_window_icon().cloned());
            let mut tray_builder = TrayIconBuilder::new()
                .tooltip(APP_DISPLAY_NAME)
                .menu(&menu);
            if let Some(icon) = tray_icon {
                tray_builder = tray_builder.icon(icon);
            }
            let _tray = tray_builder
                .on_menu_event(move |app_handle, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(w) = app_handle.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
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
                    "quit" => {
                        app_handle.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;

            // Forward window-focus requests (`fluxa://open` and `OPEN_DESKTOP_APP`) to the main window
            let mut focus_rx = core.subscribe_window_focus();
            let app_handle_focus = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while focus_rx.recv().await.is_ok() {
                    if let Some(w) = app_handle_focus.get_webview_window("main") {
                        let _ = w.unminimize();
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
            });

            // Forward batched `CoreEvent`s to the WebView
            let mut rx = core.subscribe_events();
            let app_handle_ev = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(ev) = rx.recv().await {
                    if let CoreEvent::BrowserCaptureRequested(_) = &ev {
                        if let Some(w) = app_handle_ev.get_webview_window("main") {
                            let _ = w.unminimize();
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    if let Err(e) = app_handle_ev.emit("fluxa://core-event", &ev) {
                        fluxa_core::log_error!("Failed to emit core-event to WebView: {e}");
                    }
                }
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                let close_to_tray = state
                    .core
                    .db
                    .load_settings()
                    .map(|s| s.close_to_tray)
                    .unwrap_or(true);
                if close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![fluxa_dispatch, pick_folder])
        .run(tauri::generate_context!())
        .expect("error while running Fluxa Tauri application");
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    #[test]
    fn test_tray_image_and_icon_ico_dimensions_and_frames() {
        let tray_bytes = include_bytes!("../icons/tray.png");
        let ico_bytes = include_bytes!("../icons/icon.ico");

        let img = tauri::image::Image::from_bytes(tray_bytes).expect("load tray.png");
        assert!(img.width() > 0 && img.height() > 0);
        let total_pixels = (img.width() * img.height()) as usize;
        assert_eq!(img.rgba().len(), total_pixels * 4);

        let opaque_count = img.rgba().as_chunks::<4>().0.iter().filter(|p| p[3] == 255).count();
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
}

