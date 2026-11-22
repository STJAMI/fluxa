use std::io::{self, BufReader};

use fluxa_common::HostToExtensionMessage;
use fluxa_host::{forward_to_core_over_pipe, read_native_frame, write_native_frame};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut stdout = io::stdout();

    loop {
        match read_native_frame(&mut reader) {
            Ok(Some(msg)) => {
                let reply = match forward_to_core_over_pipe(&msg).await {
                    Ok(ack) => ack,
                    Err(err) => HostToExtensionMessage::Error {
                        ok: false,
                        error: "fluxa_not_running".into(),
                        message: err.to_string(),
                    },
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
