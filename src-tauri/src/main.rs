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

#[tokio::main]
async fn main() {
    let args = CliArgs::parse();
    let core = CoreManager::open_default().expect("Failed to initialize Fluxa storage");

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
