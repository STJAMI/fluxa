#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::Parser;
use fluxa_desktop_lib::{run_desktop_app, CliArgs, DesktopLaunchOptions};

fn main() {
    let args = CliArgs::parse();
    run_desktop_app(DesktopLaunchOptions::from(args));
}
