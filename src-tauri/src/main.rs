#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::{Parser, Subcommand};
use fluxa_core::{parse_deep_link_or_cli_url, CoreManager};
use fluxa_desktop_lib::run_desktop_app;

#[derive(Parser, Debug)]
#[command(name = "fluxa", version, about = "Fluxa Download Manager")]
struct CliArgs {
    /// Start hidden in the system tray (used by Native Messaging host auto-launch).
    #[arg(long)]
    background: bool,

    /// Optional URL or `fluxa://add?...` deep link passed directly on the command line.
    #[arg(value_name = "URL")]
    direct_url: Option<String>,

    #[command(subcommand)]
    command: Option<CliSubcommand>,
}

#[derive(Subcommand, Debug)]
enum CliSubcommand {
    /// Add a download from the command line (`fluxa add <url> [--dir <path>] [--queue]`).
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

#[cfg(target_os = "windows")]
fn show_native_error_dialog(title: &str, message: &str) {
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
fn show_native_error_dialog(title: &str, message: &str) {
    eprintln!("{title}: {message}");
}

#[tokio::main]
async fn main() {
    let args = CliArgs::parse();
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

    if let Some(CliSubcommand::Add {
        url,
        dir,
        name,
        queue,
    }) = args.command
    {
        if let Ok(mut req) = parse_deep_link_or_cli_url(&url) {
            req.dir = dir.or(req.dir);
            req.file_name = name.or(req.file_name);
            if queue {
                req.start_mode = fluxa_common::StartMode::AddToQueue;
            }
            let _ = core.add_download(req).await;
        }
    } else if let Some(ref raw_url) = args.direct_url {
        if let Ok(req) = parse_deep_link_or_cli_url(raw_url) {
            let _ = core.add_download(req).await;
        }
    }

    let settings = core.db.load_settings().unwrap();
    let start_minimized = args.background || settings.start_minimized;
    run_desktop_app(core, start_minimized);
}
