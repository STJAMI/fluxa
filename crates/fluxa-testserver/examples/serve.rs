use std::sync::atomic::Ordering;
use fluxa_testserver::TestServerHandle;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut port: u16 = 8099;
    let mut throttle: u64 = 0;

    let mut args = std::env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        if let Some(val) = arg.strip_prefix("--port=") {
            port = val.parse().expect("valid port number");
        } else if arg == "--port" || arg == "-p" {
            if let Some(val) = args.next() {
                port = val.parse().expect("valid port number");
            }
        } else if let Some(val) = arg.strip_prefix("--throttle=") {
            throttle = val.parse().expect("valid throttle bytes/sec");
        } else if arg == "--throttle" || arg == "-t" {
            if let Some(val) = args.next() {
                throttle = val.parse().expect("valid throttle bytes/sec");
            }
        } else if arg == "--help" || arg == "-h" {
            println!("Fluxa Test Server");
            println!("Usage: cargo run -p fluxa-testserver --example serve -- [--port <PORT>] [--throttle <BYTES/S>]");
            return Ok(());
        } else {
            eprintln!("Unknown argument: {arg}");
        }
    }

    let server = TestServerHandle::start_on(port).await;

    if throttle > 0 {
        server.control.throttle_bps.store(throttle, Ordering::SeqCst);
    }
    // Arm flaky and expiring behaviors with realistic defaults for UI testing
    server.control.drop_first_n_ranges.store(2, Ordering::SeqCst);
    server.control.truncate_first_n_ranges.store(2, Ordering::SeqCst);
    server.control.expire_after_n_ranges.store(3, Ordering::SeqCst);

    println!("========================================================");
    println!("  Fluxa Test Server running on http://127.0.0.1:{port}");
    if throttle > 0 {
        println!("  Throttling: {throttle} bytes/s ({:.2} KB/s)", throttle as f64 / 1024.0);
    } else {
        println!("  Throttling: Unlimited");
    }
    println!("========================================================");
    println!("Available endpoints (default 50 MB if <bytes> omitted):");
    println!("  - Range:    http://127.0.0.1:{port}/range or /range/<bytes>");
    println!("  - Flaky:    http://127.0.0.1:{port}/flaky or /flaky/<bytes> (drops/truncates initial ranges)");
    println!("  - Expiring: http://127.0.0.1:{port}/expiring or /expiring/<bytes> (expires after 3 ranges with 403)");
    println!("  - No-Range: http://127.0.0.1:{port}/norange or /norange/<bytes> (single connection only)");
    println!("  - Chunked:  http://127.0.0.1:{port}/chunked or /chunked/<bytes> (streaming without Content-Length)");
    println!("  - Reset:    http://127.0.0.1:{port}/reset (re-arms flaky & expiring limits)");
    println!("========================================================");
    println!("Press Ctrl+C to stop.");

    tokio::signal::ctrl_c().await?;
    println!("\nShutting down Fluxa Test Server.");

    Ok(())
}
