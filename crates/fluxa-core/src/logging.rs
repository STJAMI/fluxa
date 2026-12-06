//! Background, non-blocking file logger for Fluxa.
//!
//! Blueprint & Part 1e Requirements:
//! - Writes to `<data_dir>\logs\fluxa.log`.
//! - Supports size rotation (10 MB limit, rotating up to 5 archive files: `fluxa.log.1`..`fluxa.log.5`).
//! - Supports daily rotation on day transition.
//! - Non-blocking: logs are pushed over an unbounded mpsc channel to a dedicated background thread.
//! - Zero file I/O on UI thread or async reactors.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::thread;

use chrono::{Datelike, Local, Utc};
use parking_lot::{Mutex, RwLock};

static LOG_TXS: RwLock<Vec<Sender<String>>> = RwLock::new(Vec::new());
static INITIALIZED_LOG_DIRS: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

pub const MAX_LOG_SIZE_BYTES: u64 = 10 * 1024 * 1024; // 10 MB
pub const MAX_ROTATIONS: usize = 5;

/// Initializes the background logger thread writing to `<data_dir>/logs/fluxa.log`.
/// Safe to call multiple times; idempotent per `data_dir` so duplicate logger threads are never spawned.
pub fn init_logging(data_dir: &Path) {
    let logs_dir = data_dir.join("logs");
    let _ = fs::create_dir_all(&logs_dir);

    let canonical_logs_dir = fs::canonicalize(&logs_dir).unwrap_or_else(|_| logs_dir.clone());
    {
        let mut guard = INITIALIZED_LOG_DIRS.lock();
        let set = guard.get_or_insert_with(HashSet::new);
        if !set.insert(canonical_logs_dir) {
            return;
        }
    }

    let (tx, rx) = channel::<String>();
    LOG_TXS.write().push(tx);

    let log_file_path = logs_dir.join("fluxa.log");

    thread::Builder::new()
        .name("fluxa-logger".to_string())
        .spawn(move || {
            let mut current_day = Local::now().day();
            let mut file = match open_log_file(&log_file_path) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!(
                        "[fluxa-logger] Failed to open log file {}: {e}",
                        log_file_path.display()
                    );
                    return;
                }
            };

            while let Ok(line) = rx.recv() {
                if line.is_empty() {
                    continue;
                }
                // Check daily rotation
                let now = Local::now();
                let today = now.day();
                let mut should_rotate = today != current_day;

                // Check size rotation
                if !should_rotate {
                    if let Ok(meta) = file.metadata() {
                        if meta.len() >= MAX_LOG_SIZE_BYTES {
                            should_rotate = true;
                        }
                    }
                }

                if should_rotate {
                    drop(file);
                    rotate_logs(&log_file_path, MAX_ROTATIONS);
                    current_day = today;
                    file = match open_log_file(&log_file_path) {
                        Ok(f) => f,
                        Err(e) => {
                            eprintln!(
                                "[fluxa-logger] Failed to re-open log file after rotation: {e}"
                            );
                            break;
                        }
                    };
                }

                let _ = writeln!(file, "{line}");
                let _ = file.flush();
            }
        })
        .expect("Failed to spawn fluxa-logger thread");
}

fn open_log_file(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

/// Rotates logs:
/// fluxa.log.5 (deleted if exists)
/// fluxa.log.4 -> fluxa.log.5
/// ...
/// fluxa.log.1 -> fluxa.log.2
/// fluxa.log   -> fluxa.log.1
pub fn rotate_logs(main_log: &Path, max_rotations: usize) {
    let parent = match main_log.parent() {
        Some(p) => p,
        None => return,
    };
    let file_stem = main_log
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("fluxa.log");

    // Remove oldest rotation if present
    let oldest = parent.join(format!("{file_stem}.{max_rotations}"));
    if oldest.exists() {
        let _ = fs::remove_file(oldest);
    }

    // Shift previous rotations down
    for i in (1..max_rotations).rev() {
        let from = parent.join(format!("{file_stem}.{i}"));
        let to = parent.join(format!("{file_stem}.{}", i + 1));
        if from.exists() {
            let _ = fs::rename(from, to);
        }
    }

    // Shift main log to .1
    let first_rot = parent.join(format!("{file_stem}.1"));
    if main_log.exists() {
        let _ = fs::rename(main_log, first_rot);
    }
}

/// Redacts sensitive credential headers (Cookie, Authorization, Proxy-Authorization, Bearer tokens)
/// so multi-cookie values past `;` never leak into log files or stderr in plaintext.
pub fn redact_sensitive_headers(raw: &str) -> String {
    static REDACT_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = REDACT_RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)((?:proxy-)?authorization:\s*)[^\r\n]+|(cookie:\s*)[^\r\n]+|(bearer\s+)[a-zA-Z0-9_\-\.]+|(cookies:\s*Some\(\x22)[^\x22]+(\x22\))",
        )
        .unwrap()
    });
    re.replace_all(raw, |caps: &regex::Captures| {
        if let Some(prefix) = caps.get(1) {
            format!("{}[REDACTED]", prefix.as_str())
        } else if let Some(prefix) = caps.get(2) {
            format!("{}[REDACTED]", prefix.as_str())
        } else if let Some(prefix) = caps.get(3) {
            format!("{}[REDACTED]", prefix.as_str())
        } else if let Some(prefix) = caps.get(4) {
            let suffix = caps.get(5).map(|m| m.as_str()).unwrap_or("\")");
            format!("{}[REDACTED]{}", prefix.as_str(), suffix)
        } else {
            "[REDACTED]".to_string()
        }
    })
    .into_owned()
}

/// Formats and pushes a log line over the channel to the background thread.
/// Non-blocking, allocation minimal.
pub fn log_entry(level: &str, target: &str, message: &str) {
    let sanitized_msg = redact_sensitive_headers(message);
    let timestamp = Utc::now().to_rfc3339();
    let line = format!("{timestamp} [{level}] [{target}] {sanitized_msg}");

    // Also mirror to stderr so terminal output is immediately visible
    eprintln!("{line}");

    let any_disconnected = {
        let txs = LOG_TXS.read();
        let mut failed = false;
        for tx in txs.iter() {
            if tx.send(line.clone()).is_err() {
                failed = true;
            }
        }
        failed
    };
    if any_disconnected {
        LOG_TXS.write().retain(|tx| tx.send(String::new()).is_ok());
    }
}

#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => {
        $crate::logging::log_entry("INFO", module_path!(), &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_debug {
    ($($arg:tt)*) => {
        $crate::logging::log_entry("DEBUG", module_path!(), &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => {
        $crate::logging::log_entry("WARN", module_path!(), &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => {
        $crate::logging::log_entry("ERROR", module_path!(), &format!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn test_rotate_logs_logic() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("fluxa.log");

        // Write initial log
        fs::write(&log_path, "log-content-initial").unwrap();
        rotate_logs(&log_path, 3);

        // fluxa.log.1 should now have the content, and fluxa.log is gone
        let rot1 = tmp.path().join("fluxa.log.1");
        assert!(rot1.exists());
        let mut s = String::new();
        File::open(&rot1).unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "log-content-initial");

        // Write second log and rotate again
        fs::write(&log_path, "log-content-second").unwrap();
        rotate_logs(&log_path, 3);

        let rot2 = tmp.path().join("fluxa.log.2");
        assert!(rot2.exists());
        let mut s2 = String::new();
        File::open(&rot2).unwrap().read_to_string(&mut s2).unwrap();
        assert_eq!(s2, "log-content-initial");

        let mut s1 = String::new();
        File::open(&rot1).unwrap().read_to_string(&mut s1).unwrap();
        assert_eq!(s1, "log-content-second");
    }

    #[test]
    fn test_privacy_redacts_cookies_and_authorization() {
        let tmp = tempfile::tempdir().unwrap();
        init_logging(tmp.path());
        log_info!("Incoming request with Cookie: session_token=secret_12345 and Authorization: Bearer secret_token_abc");
        std::thread::sleep(std::time::Duration::from_millis(100));
        let log_path = tmp.path().join("logs").join("fluxa.log");
        let content = fs::read_to_string(&log_path).unwrap();
        assert!(!content.contains("secret_12345"), "Log must not contain raw cookie value: {}", content);
        assert!(!content.contains("secret_token_abc"), "Log must not contain raw auth token: {}", content);
    }
}
