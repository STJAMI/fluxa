//! Firefox WebExtension Native Messaging wire protocol (`fluxa-host`).
//! Blueprint §3, §6, §11:
//! - 32-bit little-endian length-prefixed JSON over stdin/stdout.
//! - Strict schema and URL validation.
//! - Forwards messages to `fluxa-core` over the local Windows Named Pipe (`\\.\pipe\fluxa-core-ipc`)
//!   and auto-launches `fluxa.exe --background` if the core is not yet running.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use fluxa_common::{
    brand::{APP_NAME, APP_VERSION, NAMED_PIPE_PATH, NATIVE_HOST_NAME},
    ExtensionToHostMessage, FluxaError, FluxaResult, HostToExtensionMessage,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ClientOptions;

/// Maximum allowed Native Messaging frame size (1 MiB) to prevent memory exhaustion.
pub use fluxa_common::{validate_extension_message, MAX_NATIVE_MESSAGE_BYTES};

/// Resolves the Firefox Native Messaging manifest path corresponding to `host_exe_path`
/// (honoring `portable.flag` beside `host_exe_path` or `%APPDATA%\Fluxa\native-messaging`).
pub fn resolve_manifest_path_for_host_exe(host_exe_path: &Path) -> PathBuf {
    let exe_dir = host_exe_path.parent().unwrap_or_else(|| Path::new("."));
    let (data_dir, _) = fluxa_core::resolve_data_directory_for_exe(exe_dir);
    data_dir
        .join("native-messaging")
        .join(format!("{NATIVE_HOST_NAME}.json"))
}

/// Writes the UTF-8-without-BOM Firefox Native Messaging manifest for `host_exe_path` to
/// `manifest_path` (used by `--register-native-host` and offline manifest encoding tests).
pub fn write_native_host_manifest_for_exe(
    host_exe_path: &Path,
    manifest_path: &Path,
) -> FluxaResult<()> {
    fluxa_core::write_firefox_native_host_manifest(host_exe_path, manifest_path)
}

/// Writes BOTH Gecko (`com.fluxa.host.json`) and Chromium (`com.fluxa.host.chromium.json`)
/// UTF-8-without-BOM manifests and registers all per-user HKCU browser NativeMessagingHosts keys.
pub fn register_native_host_for_exe(host_exe_path: &Path) -> FluxaResult<PathBuf> {
    let manifest_path = resolve_manifest_path_for_host_exe(host_exe_path);
    fluxa_core::register_firefox_native_host(host_exe_path, &manifest_path)?;
    Ok(manifest_path)
}

/// Persists optional extra Chromium extension IDs and registers all browser native hosts.
pub fn register_native_host_with_extra_chromium_ids(
    host_exe_path: &Path,
    extra_ids: &[String],
) -> FluxaResult<PathBuf> {
    let manifest_path = resolve_manifest_path_for_host_exe(host_exe_path);
    if !extra_ids.is_empty() {
        let mut combined = fluxa_core::load_extra_chromium_extension_ids(&manifest_path);
        for id in extra_ids {
            if !combined.contains(id) {
                combined.push(id.clone());
            }
        }
        fluxa_core::save_extra_chromium_extension_ids(&manifest_path, &combined)?;
    }
    fluxa_core::register_firefox_native_host(host_exe_path, &manifest_path)?;
    Ok(manifest_path)
}

/// Removes `HKCU\Software\Mozilla\NativeMessagingHosts\com.fluxa.host` and deletes the
/// manifest file associated with `host_exe_path`.
pub fn unregister_native_host_for_exe(host_exe_path: &Path) -> FluxaResult<()> {
    let manifest_path = resolve_manifest_path_for_host_exe(host_exe_path);
    fluxa_core::unregister_firefox_native_host(&manifest_path)
}

/// Reads a single 32-bit length-prefixed Native Messaging JSON frame from `reader`.
pub fn read_native_frame<R: Read>(reader: &mut R) -> FluxaResult<Option<ExtensionToHostMessage>> {
    let mut len_bytes = [0u8; 4];
    match reader.read_exact(&mut len_bytes) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(FluxaError::Io(e.to_string())),
    }

    let len = u32::from_le_bytes(len_bytes) as usize;
    if len == 0 || len > MAX_NATIVE_MESSAGE_BYTES {
        return Err(FluxaError::SecurityViolation(format!(
            "Invalid Native Messaging frame length: {len}"
        )));
    }

    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;

    let msg: ExtensionToHostMessage = serde_json::from_slice(&payload)
        .map_err(|e| FluxaError::Protocol(format!("Invalid extension JSON message: {e}")))?;
    validate_extension_message(&msg)?;
    Ok(Some(msg))
}

/// Writes a single 32-bit length-prefixed Native Messaging JSON frame to `writer`.
pub fn write_native_frame<W: Write>(
    writer: &mut W,
    msg: &HostToExtensionMessage,
) -> FluxaResult<()> {
    let json =
        serde_json::to_vec(msg).map_err(|e| FluxaError::Protocol(e.to_string()))?;
    if json.len() > MAX_NATIVE_MESSAGE_BYTES {
        return Err(FluxaError::SecurityViolation(format!(
            "Outgoing Native Messaging frame exceeds maximum size ({} > {MAX_NATIVE_MESSAGE_BYTES})",
            json.len()
        )));
    }
    let len = json.len() as u32;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&json)?;
    writer.flush()?;
    Ok(())
}

const ERROR_FILE_NOT_FOUND_CODE: i32 = 2;
const ERROR_ACCESS_DENIED_CODE: i32 = 5;
const ERROR_PIPE_BUSY_CODE: i32 = 231;
const PIPE_IO_TIMEOUT: Duration = Duration::from_secs(10);

async fn roundtrip_over_pipe(
    mut client: tokio::net::windows::named_pipe::NamedPipeClient,
    msg: &ExtensionToHostMessage,
) -> FluxaResult<HostToExtensionMessage> {
    let mut line = serde_json::to_string(msg).map_err(|e| FluxaError::Protocol(e.to_string()))?;
    line.push('\n');
    tokio::time::timeout(PIPE_IO_TIMEOUT, async {
        client.write_all(line.as_bytes()).await?;
        client.flush().await?;
        let mut reader = BufReader::new(client);
        let mut resp_line = String::new();
        let n = reader.read_line(&mut resp_line).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "Core IPC pipe closed before sending reply",
            ));
        }
        Ok::<String, std::io::Error>(resp_line)
    })
    .await
    .map_err(|_| FluxaError::Io("pipe_timeout: Timed out waiting for Fluxa core IPC reply".into()))?
    .map_err(|e| FluxaError::Io(e.to_string()))
    .and_then(|resp_line| {
        serde_json::from_str::<HostToExtensionMessage>(resp_line.trim())
            .map_err(|e| FluxaError::Protocol(format!("Invalid reply from core pipe: {e}")))
    })
}

/// Opens the Fluxa IPC named pipe client, retrying on `ERROR_PIPE_BUSY` (OS error 231)
/// with short exponential backoff up to ~2 seconds before failing.
async fn open_pipe_with_busy_retry(
    pipe_path: &str,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let mut delay_ms = 15u64;
    loop {
        match ClientOptions::new().open(pipe_path) {
            Ok(client) => return Ok(client),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY_CODE) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(e);
                }
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                delay_ms = (delay_ms.saturating_mul(2)).min(100);
            }
            Err(e) => return Err(e),
        }
    }
}

/// Forwards an `ExtensionToHostMessage` to the running `fluxa` core over the Windows Named Pipe,
/// launching `fluxa.exe --background` if the pipe is not yet open.
pub async fn forward_to_core_over_pipe(
    msg: &ExtensionToHostMessage,
) -> FluxaResult<HostToExtensionMessage> {
    let pipe_path = std::env::var("FLUXA_IPC_PIPE").unwrap_or_else(|_| NAMED_PIPE_PATH.to_string());
    forward_to_core_over_pipe_path(msg, &pipe_path).await
}

/// Forwards an `ExtensionToHostMessage` to a specific named pipe path.
pub async fn forward_to_core_over_pipe_path(
    msg: &ExtensionToHostMessage,
    pipe_path: &str,
) -> FluxaResult<HostToExtensionMessage> {
    if let ExtensionToHostMessage::Ping = msg {
        if let Ok(client) = open_pipe_with_busy_retry(pipe_path).await {
            if let Ok(reply) = roundtrip_over_pipe(client, msg).await {
                return Ok(reply);
            }
        }
        return Ok(HostToExtensionMessage::StatusAck {
            ok: true,
            app_name: APP_NAME.to_string(),
            version: APP_VERSION.to_string(),
            connected: false,
            active_downloads: 0,
        });
    }

    if let ExtensionToHostMessage::Handshake { .. } = msg {
        if let Ok(client) = open_pipe_with_busy_retry(pipe_path).await {
            if let Ok(reply) = roundtrip_over_pipe(client, msg).await {
                return Ok(reply);
            }
        }
        return Ok(HostToExtensionMessage::HandshakeAck {
            ok: true,
            app_name: APP_NAME.to_string(),
            host_version: APP_VERSION.to_string(),
            core_running: false,
        });
    }

    // Passive background notifications (`SniffedMedia`, `GetTabMedia`) must NEVER auto-launch
    // `fluxa.exe` when the desktop app is not running.
    if matches!(msg, ExtensionToHostMessage::SniffedMedia(_)) {
        if let Ok(client) = open_pipe_with_busy_retry(pipe_path).await {
            if let Ok(reply) = roundtrip_over_pipe(client, msg).await {
                return Ok(reply);
            }
        }
        return Ok(HostToExtensionMessage::DownloadAccepted {
            ok: true,
            download_id: "ignored_core_offline".into(),
        });
    }

    if let ExtensionToHostMessage::GetTabMedia { tab_id } = msg {
        if let Ok(client) = open_pipe_with_busy_retry(pipe_path).await {
            if let Ok(reply) = roundtrip_over_pipe(client, msg).await {
                return Ok(reply);
            }
        }
        return Ok(HostToExtensionMessage::TabMediaList {
            ok: true,
            tab_id: *tab_id,
            items: Vec::new(),
        });
    }

    let spawn_in_background = !matches!(msg, ExtensionToHostMessage::OpenApp);
    let pipe = match open_pipe_with_busy_retry(pipe_path).await {
        Ok(client) => client,
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED_CODE) => {
            return Err(FluxaError::SecurityViolation(format!(
                "Access denied opening Fluxa core named pipe: {e}"
            )));
        }
        Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND_CODE) => {
            try_spawn_core(spawn_in_background).map_err(|reason| {
                FluxaError::Io(format!("Could not connect to Fluxa core named pipe: {reason}"))
            })?;
            let mut connected = None;
            // Poll up to ~8 seconds for cold-start fluxa.exe to bind its named pipe
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if let Ok(c) = open_pipe_with_busy_retry(pipe_path).await {
                    connected = Some(c);
                    break;
                }
            }
            connected.ok_or_else(|| {
                FluxaError::Io(
                    "pipe_timeout: Launched Fluxa but timed out waiting for core named pipe".into(),
                )
            })?
        }
        Err(e) => {
            return Err(FluxaError::Io(format!(
                "Could not connect to Fluxa core named pipe: {e}"
            )));
        }
    };

    roundtrip_over_pipe(pipe, msg).await
}

fn try_spawn_core(background: bool) -> Result<(), String> {
    let cur_exe = std::env::current_exe()
        .map_err(|e| format!("failed to locate fluxa-host.exe: {e}"))?;
    let dir = cur_exe
        .parent()
        .ok_or_else(|| "fluxa-host.exe has no parent directory".to_string())?;
    // Avoid spawning stale binary if running inside test target directory `deps`
    if dir.file_name().and_then(|s| s.to_str()) == Some("deps") {
        return Err("fluxa.exe auto-spawn is disabled in test runner directory".into());
    }
    let core_exe = dir.join("fluxa.exe");
    if !core_exe.is_file() {
        return Err(format!("fluxa.exe not found at {}", core_exe.display()));
    }

    let build_cmd = |flags: u32| {
        let mut cmd = std::process::Command::new(&core_exe);
        if background {
            cmd.arg("--background");
        }
        // Detach completely from Firefox Native Messaging stdio pipes
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(flags);
        }
        #[cfg(not(windows))]
        {
            let _ = flags;
        }
        cmd
    };

    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    match build_cmd(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Ok(_) => Ok(()),
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED_CODE) => {
            build_cmd(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS)
                .spawn()
                .map(|_| ())
                .map_err(|err| format!("failed to spawn fluxa.exe: {err}"))
        }
        Err(e) => Err(format!("failed to spawn fluxa.exe: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn native_messaging_frame_roundtrip_and_security_validation() {
        let req = ExtensionToHostMessage::Handshake {
            extension_version: "1.0.0".into(),
        };
        let json = serde_json::to_vec(&req).unwrap();
        let mut wire = Vec::new();
        wire.extend_from_slice(&(json.len() as u32).to_le_bytes());
        wire.extend_from_slice(&json);

        let mut cursor = Cursor::new(wire);
        let decoded = read_native_frame(&mut cursor).unwrap().unwrap();
        assert_eq!(decoded, req);

        // Reject javascript: or file: URLs
        let bad = ExtensionToHostMessage::CaptureDownload {
            url: "file:///C:/Windows/System32/cmd.exe".into(),
            file_name: None,
            referer: None,
            user_agent: None,
            cookies: None,
            headers: Default::default(),
            size: None,
            content_type: None,
            page_url: None,
            open_dialog: false,
            queue_id: None,
            media_type: None,
            auto_start: None,
        };
        assert!(validate_extension_message(&bad).is_err());
    }

    #[test]
    fn native_host_manifest_writes_valid_utf8_without_bom_for_non_ascii_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let non_ascii_dir = tmp.path().join("Jörg_日本語_Загрузки_Fluxa");
        std::fs::create_dir_all(&non_ascii_dir).unwrap();
        // Place portable.flag so resolve_manifest_path_for_host_exe resolves inside non_ascii_dir/data
        std::fs::write(
            non_ascii_dir.join(fluxa_common::brand::PORTABLE_FLAG_FILE),
            b"",
        )
        .unwrap();

        let host_exe = non_ascii_dir.join("fluxa-host.exe");
        std::fs::write(&host_exe, b"stub").unwrap();

        let manifest_path = resolve_manifest_path_for_host_exe(&host_exe);
        assert_eq!(
            manifest_path,
            non_ascii_dir
                .join("data")
                .join("native-messaging")
                .join("com.fluxa.host.json")
        );

        write_native_host_manifest_for_exe(&host_exe, &manifest_path).unwrap();

        let raw_bytes = std::fs::read(&manifest_path).unwrap();
        assert!(
            !raw_bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
            "manifest JSON must never start with a UTF-8 BOM"
        );
        let utf8_text =
            std::str::from_utf8(&raw_bytes).expect("manifest must be valid UTF-8, never ANSI/CP1252");
        let parsed: fluxa_core::FirefoxNativeHostManifest =
            serde_json::from_str(utf8_text).expect("valid Firefox native host JSON");

        assert_eq!(parsed.name, "com.fluxa.host");
        assert_eq!(parsed.kind, "stdio");
        assert_eq!(parsed.allowed_extensions, vec!["fluxa-extension@fluxa.app"]);
        assert!(
            parsed.path.contains("Jörg_日本語_Загрузки_Fluxa"),
            "non-ASCII directory characters must survive roundtrip intact: {}",
            parsed.path
        );
        assert!(
            !parsed.path.starts_with(r"\\?\"),
            "manifest path must not start with verbatim \\\\?\\ prefix: {}",
            parsed.path
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn pipe_client_retries_error_pipe_busy_without_failing() {
        use tokio::net::windows::named_pipe::ServerOptions;

        let pipe_name = format!(r"\\.\pipe\fluxa-host-busy-{}", uuid::Uuid::new_v4());
        // Create single instance (max_instances(1)) and occupy it immediately so a second open
        // gets ERROR_PIPE_BUSY (231) until a new server instance is created 80ms later.
        let server1 = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&pipe_name)
            .unwrap();
        let _busy_client = ClientOptions::new().open(&pipe_name).unwrap();
        server1.connect().await.unwrap();

        let pipe_for_srv2 = pipe_name.clone();
        let srv_task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let server2 = ServerOptions::new().create(&pipe_for_srv2).unwrap();
            server2.connect().await.unwrap();
            let mut reader = BufReader::new(server2);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let ack = HostToExtensionMessage::HandshakeAck {
                ok: true,
                app_name: APP_NAME.to_string(),
                host_version: APP_VERSION.to_string(),
                core_running: true,
            };
            let mut resp = serde_json::to_string(&ack).unwrap();
            resp.push('\n');
            reader.get_mut().write_all(resp.as_bytes()).await.unwrap();
            reader.get_mut().flush().await.unwrap();
        });

        let reply = forward_to_core_over_pipe_path(
            &ExtensionToHostMessage::Handshake {
                extension_version: "1.0.0".into(),
            },
            &pipe_name,
        )
        .await
        .unwrap();

        srv_task.await.unwrap();
        assert_eq!(
            reply,
            HostToExtensionMessage::HandshakeAck {
                ok: true,
                app_name: APP_NAME.to_string(),
                host_version: APP_VERSION.to_string(),
                core_running: true,
            }
        );
    }

    #[tokio::test]
    async fn passive_sniffed_media_does_not_spawn_core_when_pipe_offline() {
        let missing_pipe = format!(r"\\.\pipe\fluxa-offline-{}", uuid::Uuid::new_v4());
        let msg = ExtensionToHostMessage::SniffedMedia(fluxa_common::SniffedMediaItem {
            id: "sniff-1".into(),
            tab_id: 7,
            tab_url: "https://example.com/watch".into(),
            tab_title: "Example".into(),
            media_url: "https://cdn.example.com/video.m3u8".into(),
            content_type: "application/vnd.apple.mpegurl".into(),
            size: None,
            kind: fluxa_common::DownloadKind::Hls,
            detected_at: 1_735_689_600,
            headers: Default::default(),
        });

        let start = std::time::Instant::now();
        let reply = forward_to_core_over_pipe_path(&msg, &missing_pipe)
            .await
            .unwrap();
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "passive SniffedMedia must return immediately without spawning/polling core"
        );
        assert_eq!(
            reply,
            HostToExtensionMessage::DownloadAccepted {
                ok: true,
                download_id: "ignored_core_offline".into(),
            }
        );
    }

    #[cfg(all(windows, target_env = "msvc"))]
    #[test]
    fn win7_thunk_wait_on_address_fallback_handles_mismatch_timeout_and_concurrent_wakes() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;

        extern "C" {
            fn fluxa_win7_fallback_wait_on_address(
                address: *mut std::ffi::c_void,
                compare_address: *mut std::ffi::c_void,
                address_size: usize,
                milliseconds: u32,
            ) -> i32;
            fn fluxa_win7_fallback_wake_single(address: *mut std::ffi::c_void);
            fn fluxa_win7_fallback_wake_all(address: *mut std::ffi::c_void);
        }

        // 1. Invalid address size fails cleanly
        let mut val: u32 = 1;
        let mut cmp: u32 = 1;
        let bad = unsafe {
            fluxa_win7_fallback_wait_on_address(
                (&mut val as *mut u32).cast(),
                (&mut cmp as *mut u32).cast(),
                3,
                10,
            )
        };
        assert_eq!(bad, 0);

        // 2. Value mismatch returns TRUE immediately without sleeping
        cmp = 2;
        let fast = unsafe {
            fluxa_win7_fallback_wait_on_address(
                (&mut val as *mut u32).cast(),
                (&mut cmp as *mut u32).cast(),
                4,
                5_000,
            )
        };
        assert_eq!(fast, 1);

        // 3. Matching value times out cleanly
        cmp = 1;
        let timed_out = unsafe {
            fluxa_win7_fallback_wait_on_address(
                (&mut val as *mut u32).cast(),
                (&mut cmp as *mut u32).cast(),
                4,
                25,
            )
        };
        assert_eq!(timed_out, 0);

        // 4. Multi-threaded WakeSingle and WakeAll wake waiting threads cleanly
        let shared = Arc::new(AtomicU32::new(0));
        let woken_count = Arc::new(AtomicU32::new(0));
        let mut handles = Vec::new();
        for _ in 0..3 {
            let s = Arc::clone(&shared);
            let w = Arc::clone(&woken_count);
            handles.push(std::thread::spawn(move || {
                let mut expected: u32 = 0;
                while s.load(Ordering::Acquire) == 0 {
                    let ok = unsafe {
                        fluxa_win7_fallback_wait_on_address(
                            s.as_ptr().cast(),
                            (&mut expected as *mut u32).cast(),
                            4,
                            2_000,
                        )
                    };
                    assert_eq!(ok, 1, "waiter should be woken before timeout");
                }
                w.fetch_add(1, Ordering::AcqRel);
            }));
        }
        std::thread::sleep(Duration::from_millis(30));
        shared.store(1, Ordering::Release);
        unsafe {
            fluxa_win7_fallback_wake_single(shared.as_ptr().cast());
            fluxa_win7_fallback_wake_all(shared.as_ptr().cast());
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(woken_count.load(Ordering::Acquire), 3);
    }

    #[cfg(all(windows, target_env = "msvc"))]
    #[test]
    fn win7_thunk_prng_precise_time_ole32_and_cert_chain_sizes_work() {
        #[repr(C)]
        struct FileTime {
            low: u32,
            high: u32,
        }

        extern "C" {
            fn fluxa_win7_fallback_process_prng(buf: *mut u8, len: usize) -> i32;
            fn fluxa_win7_fallback_precise_time(ft: *mut FileTime);
            fn fluxa_win7_cert_chain_para_size() -> u32;
            fn fluxa_win7_cert_chain_engine_config_size() -> u32;
        }
        extern "system" {
            fn CoTaskMemAlloc(cb: usize) -> *mut std::ffi::c_void;
            fn CoTaskMemFree(pv: *mut std::ffi::c_void);
            fn RoOriginateErrorW(error: i32, cch_max: u32, msg: *const u16) -> i32;
        }

        let mut buf1 = [0u8; 64];
        let mut buf2 = [0u8; 64];
        assert_eq!(unsafe { fluxa_win7_fallback_process_prng(buf1.as_mut_ptr(), buf1.len()) }, 1);
        assert_eq!(unsafe { fluxa_win7_fallback_process_prng(buf2.as_mut_ptr(), buf2.len()) }, 1);
        assert_ne!(buf1, buf2, "RtlGenRandom fallback must produce distinct random buffers");

        let mut ft = FileTime { low: 0, high: 0 };
        unsafe { fluxa_win7_fallback_precise_time(&mut ft) };
        let combined = ((ft.high as u64) << 32) | (ft.low as u64);
        assert!(combined > 130_000_000_000_000_000, "FILETIME should be a valid post-2012 timestamp");

        let mem = unsafe { CoTaskMemAlloc(128) };
        assert!(!mem.is_null(), "ole32 CoTaskMemAlloc thunk must allocate memory");
        unsafe { CoTaskMemFree(mem) };

        let _ = unsafe { RoOriginateErrorW(-1, 0, std::ptr::null()) };

        let para_sz = unsafe { fluxa_win7_cert_chain_para_size() };
        let cfg_sz = unsafe { fluxa_win7_cert_chain_engine_config_size() };
        #[cfg(target_arch = "x86_64")]
        {
            assert_eq!(para_sz, 80);
            assert_eq!(cfg_sz, 80);
        }
        #[cfg(target_arch = "x86")]
        {
            assert_eq!(para_sz, 44);
            assert_eq!(cfg_sz, 48);
        }
    }

    #[cfg(all(windows, target_env = "msvc"))]
    #[test]
    fn pe_audit_confirms_current_binary_has_zero_win8_or_dynamic_crt_imports() {
        let exe = std::env::current_exe().unwrap();
        let info = fluxa_common::pe_audit::parse_pe_file(&exe).unwrap();
        #[cfg(target_arch = "x86_64")]
        let expected_machine = fluxa_common::pe_audit::IMAGE_FILE_MACHINE_AMD64;
        #[cfg(target_arch = "x86")]
        let expected_machine = fluxa_common::pe_audit::IMAGE_FILE_MACHINE_I386;

        let violations =
            fluxa_common::pe_audit::audit_win7_compatibility(&info, Some(expected_machine), None);
        assert!(
            violations.is_empty(),
            "Windows 7 PE audit violations in {}: {violations:?}",
            exe.display()
        );
    }
}
