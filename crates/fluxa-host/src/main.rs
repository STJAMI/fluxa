use std::io::{self, BufReader};

use fluxa_common::HostToExtensionMessage;
use fluxa_host::{
    forward_to_core_over_pipe, read_native_frame, register_native_host_with_extra_chromium_ids,
    unregister_native_host_for_exe, write_native_frame,
};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--register-native-host") {
        let cur_exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Failed to resolve fluxa-host executable path: {e}");
                std::process::exit(1);
            }
        };
        let mut extra_ids = Vec::new();
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if arg == "--chromium-id" {
                if let Some(id) = iter.next() {
                    extra_ids.push(id.clone());
                }
            } else if let Some(id) = arg.strip_prefix("--chromium-id=") {
                extra_ids.push(id.to_string());
            }
        }
        if let Err(e) = register_native_host_with_extra_chromium_ids(&cur_exe, &extra_ids) {
            eprintln!("Failed to register browser native messaging hosts: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.iter().any(|a| a == "--unregister-native-host") {
        let cur_exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Failed to resolve fluxa-host executable path: {e}");
                std::process::exit(1);
            }
        };
        if let Err(e) = unregister_native_host_for_exe(&cur_exe) {
            eprintln!("Failed to unregister Firefox native messaging host: {e}");
            std::process::exit(1);
        }
        return;
    }
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut stdout = io::stdout();

    loop {
        match read_native_frame(&mut reader) {
            Ok(Some(msg)) => {
                let reply = match forward_to_core_over_pipe(&msg).await {
                    Ok(ack) => ack,
                    Err(err) => {
                        let error_code = match &err {
                            fluxa_common::FluxaError::SecurityViolation(_) => "access_denied",
                            fluxa_common::FluxaError::Protocol(_) => "protocol_error",
                            fluxa_common::FluxaError::Io(msg) if msg.starts_with("pipe_timeout:") => {
                                "pipe_timeout"
                            }
                            _ => "fluxa_not_running",
                        };
                        HostToExtensionMessage::Error {
                            ok: false,
                            error: error_code.into(),
                            message: err.to_string(),
                        }
                    }
                };
                if write_native_frame(&mut stdout, &reply).is_err() {
                    break;
                }
            }
            Ok(None) => break,
            Err(err) => {
                let error_code = match &err {
                    fluxa_common::FluxaError::SecurityViolation(_) => "security_violation",
                    fluxa_common::FluxaError::Protocol(_) => "protocol_error",
                    _ => "invalid_frame",
                };
                let _ = write_native_frame(
                    &mut stdout,
                    &HostToExtensionMessage::Error {
                        ok: false,
                        error: error_code.into(),
                        message: err.to_string(),
                    },
                );
                break;
            }
        }
    }
}
