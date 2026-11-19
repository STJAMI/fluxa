//! Tauri 2 desktop shell for Fluxa Download Manager.
//! Blueprint §2, §3, §7:
//! - Applies Windows 11 Mica vibrancy (with Acrylic fallback).
//! - Exposes typed command dispatcher (`fluxa_dispatch`) and forwards batched `CoreEvent`s.
//! - Runs the local Windows Named Pipe server (`\\.\pipe\fluxa-core-ipc`) for `fluxa-host`.
//! - System tray icon with Pause All, Resume All, Speed Limit toggle, Show Window, and Exit.

use std::sync::Arc;

use fluxa_common::{
    brand::{APP_DISPLAY_NAME, APP_NAME, APP_VERSION, NAMED_PIPE_PATH},
    AddDownloadRequest, CoreCommand, CoreEvent, ExtensionToHostMessage, HostToExtensionMessage,
    StartMode,
};
use fluxa_core::{register_firefox_native_host, CoreManager};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager, State, WindowEvent,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ServerOptions;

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

/// Starts the Windows Named Pipe listener (`\\.\pipe\fluxa-core-ipc`) so `fluxa-host.exe`
/// (Firefox Native Messaging bridge) can send captured downloads and sniffed media.
pub fn spawn_named_pipe_ipc_server(core: Arc<CoreManager>, app_handle: Option<AppHandle>) {
    tauri::async_runtime::spawn(async move {
        loop {
            let Ok(server) = ServerOptions::new()
                .first_pipe_instance(false)
                .create(NAMED_PIPE_PATH)
            else {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                continue;
            };

            if server.connect().await.is_err() {
                continue;
            }

            let core_conn = Arc::clone(&core);
            let app_conn = app_handle.clone();
            tauri::async_runtime::spawn(async move {
                let mut reader = BufReader::new(server);
                let mut line = String::new();
                while reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                    let reply = handle_extension_pipe_line(&core_conn, app_conn.as_ref(), &line).await;
                    if let Ok(mut json) = serde_json::to_string(&reply) {
                        json.push('\n');
                        let _ = reader.get_mut().write_all(json.as_bytes()).await;
                        let _ = reader.get_mut().flush().await;
                    }
                    line.clear();
                }
            });
        }
    });
}

async fn handle_extension_pipe_line(
    core: &Arc<CoreManager>,
    app: Option<&AppHandle>,
    line: &str,
) -> HostToExtensionMessage {
    let parsed: Result<ExtensionToHostMessage, _> = serde_json::from_str(line.trim());
    match parsed {
        Ok(ExtensionToHostMessage::Handshake { .. }) => HostToExtensionMessage::HandshakeAck {
            app_name: APP_NAME.to_string(),
            host_version: APP_VERSION.to_string(),
            core_running: true,
        },
        Ok(ExtensionToHostMessage::CaptureDownload {
            url,
            file_name,
            referer,
            user_agent,
            cookies,
            headers,
            size,
            page_url,
            open_dialog,
            ..
        }) => {
            let req = AddDownloadRequest {
                url,
                mirrors: Vec::new(),
                file_name,
                dir: None,
                category_id: None,
                queue_id: None,
                max_connections: None,
                speed_limit_bps: None,
                referer,
                user_agent,
                headers,
                cookies,
                auth: None,
                proxy: None,
                ignore_tls_errors: None,
                checksum_algo: None,
                expected_checksum: None,
                conflict_policy: Default::default(),
                start_mode: StartMode::StartNow,
                post_action: Default::default(),
                media_format_id: None,
                subtitle_langs: None,
                audio_only_format: None,
                selected_file_indices: None,
                sequential_torrent: None,
                tags: Vec::new(),
                notes: None,
                page_url,
                known_size: size,
            };

            if open_dialog {
                if let Some(h) = app {
                    if let Some(w) = h.get_webview_window("main") {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
                core.emit(CoreEvent::BrowserCaptureRequested(Box::new(req)));
                HostToExtensionMessage::DownloadAccepted {
                    download_id: "dialog".into(),
                }
            } else {
                match core.add_download(req).await {
                    Ok(item) => HostToExtensionMessage::DownloadAccepted {
                        download_id: item.id,
                    },
                    Err(err) => HostToExtensionMessage::Error {
                        message: err.to_string(),
                    },
                }
            }
        }
        Ok(ExtensionToHostMessage::SniffedMedia(media)) => {
            core.record_sniffed_media(media);
            HostToExtensionMessage::DownloadAccepted {
                download_id: "sniffed".into(),
            }
        }
        Ok(ExtensionToHostMessage::GetTabMedia { tab_id }) => {
            let items = core.list_tab_media(tab_id);
            HostToExtensionMessage::TabMediaList { tab_id, items }
        }
        Ok(ExtensionToHostMessage::BatchLinks {
            urls,
            referer,
            cookies,
            page_url,
        }) => {
            for u in urls {
                let req = AddDownloadRequest {
                    url: u,
                    mirrors: Vec::new(),
                    file_name: None,
                    dir: None,
                    category_id: None,
                    queue_id: Some("main".into()),
                    max_connections: None,
                    speed_limit_bps: None,
                    referer: referer.clone(),
                    user_agent: None,
                    headers: Default::default(),
                    cookies: cookies.clone(),
                    auth: None,
                    proxy: None,
                    ignore_tls_errors: None,
                    checksum_algo: None,
                    expected_checksum: None,
                    conflict_policy: Default::default(),
                    start_mode: StartMode::AddToQueue,
                    post_action: Default::default(),
                    media_format_id: None,
                    subtitle_langs: None,
                    audio_only_format: None,
                    selected_file_indices: None,
                    sequential_torrent: None,
                    tags: Vec::new(),
                    notes: None,
                    page_url: page_url.clone(),
                    known_size: None,
                };
                let _ = core.add_download(req).await;
            }
            HostToExtensionMessage::DownloadAccepted {
                download_id: "batch".into(),
            }
        }
        Ok(ExtensionToHostMessage::SupplyRefreshedLink {
            download_id,
            new_url,
            cookies,
            headers,
        }) => {
            let _ = core
                .handle_command(CoreCommand::RefreshExpiredLink {
                    id: download_id.clone(),
                    new_url,
                    cookies,
                    headers,
                })
                .await;
            HostToExtensionMessage::DownloadAccepted { download_id }
        }
        Err(err) => HostToExtensionMessage::Error {
            message: format!("Malformed message: {err}"),
        },
    }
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
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
            if let Some(state) = app.try_state::<AppState>() {
                let core = Arc::clone(&state.core);
                for arg in argv.into_iter().skip(1) {
                    if !arg.starts_with('-') {
                        if let Ok(req) = fluxa_core::parse_deep_link_or_cli_url(&arg) {
                            tauri::async_runtime::spawn(async move {
                                let _ = core.add_download(req).await;
                            });
                            break;
                        }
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

            // Register Firefox Native Messaging Host on startup if `fluxa-host.exe` sits next to `fluxa.exe`
            if let Ok(cur_exe) = std::env::current_exe() {
                if let Some(dir) = cur_exe.parent() {
                    let host_exe = dir.join("fluxa-host.exe");
                    let manifest_path = core.data_dir.join("com.fluxa.host.json");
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
                    if let Ok(req) = fluxa_core::parse_deep_link_or_cli_url(&raw_url) {
                        let _ = core_cli.add_download(req).await;
                    }
                }
            });

            let settings = core.db.load_settings().unwrap_or_else(|err| {
                fluxa_core::log_warn!("Failed to load settings from DB: {err}; falling back to seeded defaults");
                fluxa_core::StorageDb::default_settings()
            });
            let start_minimized = opts.background || settings.start_minimized;

            if let Some(window) = app.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                {
                    if window_vibrancy::apply_mica(&window, None).is_err() {
                        let _ = window_vibrancy::apply_acrylic(&window, Some((11, 13, 20, 210)));
                    }
                }
                if start_minimized {
                    let _ = window.hide();
                }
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

            // Forward batched `CoreEvent`s to the WebView
            let mut rx = core.subscribe_events();
            let app_handle_ev = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(ev) = rx.recv().await {
                    if let Err(e) = app_handle_ev.emit("fluxa://core-event", &ev) {
                        fluxa_core::log_error!("Failed to emit core-event to WebView: {e}");
                    }
                }
            });

            spawn_named_pipe_ipc_server(Arc::clone(&core), Some(app.handle().clone()));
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
        .invoke_handler(tauri::generate_handler![fluxa_dispatch])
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

        let opaque_count = img.rgba().chunks_exact(4).filter(|p| p[3] == 255).count();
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

