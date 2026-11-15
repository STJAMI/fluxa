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

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::{Parser, Subcommand};
use fluxa_desktop_lib::{run_desktop_app, DesktopLaunchOptions};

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

#[derive(Subcommand, Debug, Clone)]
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

fn main() {
    let args = CliArgs::parse();
    let add_args = args.command.and_then(|c| match c {
        CliSubcommand::Add {
            url,
            dir,
            name,
            queue,
        } => Some((url, dir, name, queue)),
    });

    run_desktop_app(DesktopLaunchOptions {
        background: args.background,
        direct_url: args.direct_url,
        add_args,
    });
}
