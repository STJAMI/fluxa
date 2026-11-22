//! Integration tests for Windows Named Pipe Native Messaging, cookie/referer forwarding,
//! privacy redacting, and manifest generation.

use std::sync::Arc;
use std::time::Duration;

use fluxa_common::{
    DownloadStatus, ExtensionToHostMessage, HostToExtensionMessage, ProxyConfig,
};
use fluxa_testserver::TestServerHandle;
use tempfile::TempDir;

use crate::db::StorageDb;
use crate::manager::CoreManager;

fn create_test_manager(tmp: &TempDir) -> Arc<CoreManager> {
    let db = Arc::new(StorageDb::open_in_memory().expect("open test in-memory db"));
    let mut settings = db.load_settings().expect("load default settings");
    settings.proxy = ProxyConfig::none();
    settings.prevent_sleep_while_downloading = false;
    settings.toast_on_complete = false;
    settings.default_download_dir = tmp.path().to_string_lossy().to_string();
    db.save_settings(&settings).expect("save test settings");

    CoreManager::new(db, tmp.path().to_path_buf(), false)
}

#[tokio::test]
async fn test_native_messaging_e2e_named_pipe_downloads_with_cookies_and_referer() {
    #[cfg(not(windows))]
    {
        return;
    }

    #[cfg(windows)]
    {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::windows::named_pipe::ClientOptions;

        let tmp = TempDir::new().unwrap();
        let pipe_name = format!(r"\\.\pipe\fluxa-test-ipc-{}", uuid::Uuid::new_v4());

        let server = TestServerHandle::start().await;
        let test_url = server.url("/range/1048576");

        let mgr = create_test_manager(&tmp);
        mgr.set_ipc_pipe_name(Some(pipe_name.clone()));
        mgr.start_event_loop();

        // Connect client to named pipe server with retry
        let mut client = None;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Ok(c) = ClientOptions::new().open(&pipe_name) {
                client = Some(c);
                break;
            }
        }
        let mut pipe = client.expect("Connected to named pipe server");

        // Send framed JSON message
        let send_cookie = "session_token=secret_test_token_123; user_id=test_999";
        let send_referer = "https://example.com/source-article";

        let ext_msg = serde_json::json!({
            "type": "add_download",
            "url": test_url,
            "referrer": send_referer,
            "cookies": send_cookie,
            "auto_start": true,
            "show_dialog": false
        });

        let mut line = serde_json::to_string(&ext_msg).unwrap();
        line.push('\n');
        pipe.write_all(line.as_bytes()).await.unwrap();
        pipe.flush().await.unwrap();

        // Read response from core
        let mut reader = BufReader::new(pipe);
        let mut resp_line = String::new();
        reader.read_line(&mut resp_line).await.unwrap();

        let reply: HostToExtensionMessage = serde_json::from_str(resp_line.trim()).unwrap();
        let download_id = match reply {
            HostToExtensionMessage::DownloadAccepted { ok, download_id } => {
                assert!(ok, "Expected ok: true");
                download_id
            }
            other => panic!("Expected DownloadAccepted, got: {other:?}"),
        };

        // Wait for download to finish
        let mut completed = false;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Ok(downloads) = mgr.db.list_downloads() {
                if let Some(d) = downloads.iter().find(|x| x.id == download_id) {
                    if d.status == DownloadStatus::Completed {
                        completed = true;
                        break;
                    }
                }
            }
        }
        assert!(completed, "Download should complete successfully");

        // Assert testserver received exact Cookie and Referer headers
        let recorded = server.control.recorded_requests.lock().unwrap().clone();
        assert!(!recorded.is_empty(), "Test server should record incoming requests");

        let mut found_matching_request = false;
        for (path, headers) in recorded {
            if path.contains("range") {
                let cookie_val = headers.get("cookie").map(|s| s.as_str()).unwrap_or("");
                let referer_val = headers.get("referer").map(|s| s.as_str()).unwrap_or("");

                if cookie_val.contains("session_token=secret_test_token_123")
                    && referer_val == send_referer
                {
                    found_matching_request = true;
                    break;
                }
            }
        }
        assert!(
            found_matching_request,
            "Expected test server to receive request with Cookie and Referer headers"
        );
    }
}

#[tokio::test]
async fn test_native_messaging_privacy_sanitizes_cookies_and_auth_in_logs() {
    let tmp = TempDir::new().unwrap();
    let data_dir = tmp.path().to_path_buf();
    crate::logging::init_logging(&data_dir);

    // Issue log entries containing sensitive tokens
    let sensitive_cookie = "secret_session_token_xyz987";
    let sensitive_bearer = "secret_bearer_token_abc567";

    crate::log_info!("Handling request with Cookie: session={sensitive_cookie}");
    crate::log_warn!("Authorization: Bearer {sensitive_bearer}");

    let log_path = data_dir.join("fluxa.log");
    if log_path.exists() {
        let content = std::fs::read_to_string(&log_path).unwrap_or_default();
        assert!(
            !content.contains(sensitive_cookie),
            "Log file must not contain raw session cookie value: {content}"
        );
        assert!(
            !content.contains(sensitive_bearer),
            "Log file must not contain raw bearer token: {content}"
        );
    }
}

#[tokio::test]
async fn test_native_host_unreachable_pipe_returns_fluxa_not_running_error() {
    // When the pipe is non-existent/unreachable, forward_to_core_over_pipe_path returns an Io error
    let unreachable_pipe = format!(r"\\.\pipe\fluxa-nonexistent-{}", uuid::Uuid::new_v4());

    let msg = ExtensionToHostMessage::CaptureDownload {
        url: "https://example.com/video.mp4".into(),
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
        auto_start: Some(true),
    };

    let result = fluxa_host::forward_to_core_over_pipe_path(&msg, &unreachable_pipe).await;
    // Client connection to non-existent pipe must fail
    assert!(result.is_err(), "Must return error when pipe is unreachable");
}

#[test]
fn test_native_host_manifest_no_bom_and_valid_structure() {
    let tmp = TempDir::new().unwrap();
    let manifest_path = tmp.path().join("com.fluxa.host.json");
    let host_exe = tmp.path().join("fluxa-host.exe");

    crate::ipc::register_firefox_native_host(&host_exe, &manifest_path).unwrap();

    let bytes = std::fs::read(&manifest_path).unwrap();
    // Validate NO UTF-8 BOM
    assert!(
        !bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
        "Manifest must NOT start with UTF-8 BOM [0xEF, 0xBB, 0xBF]"
    );

    let content = String::from_utf8(bytes).unwrap();
    let val: serde_json::Value = serde_json::from_str(&content).unwrap();

    assert_eq!(val["name"], "com.fluxa.host");
    assert_eq!(val["type"], "stdio");
    let exts = val["allowed_extensions"].as_array().expect("allowed_extensions");
    assert!(
        exts.iter().any(|e| e == "fluxa-extension@fluxa.app"),
        "allowed_extensions must contain fluxa-extension@fluxa.app"
    );

    let status = crate::ipc::get_firefox_native_host_status(&host_exe, &manifest_path);
    assert_eq!(status.manifest_path, manifest_path.to_string_lossy());
    assert_eq!(status.host_exe_path, host_exe.to_string_lossy());
}


// ─── Test: download_id-based OpenFolder lookup finds item and marks it file-missing ─────────────
#[tokio::test]
async fn test_open_folder_with_download_id_marks_file_missing() {
    let tmp = TempDir::new().unwrap();
    let mgr = create_test_manager(&tmp);

    // Insert a completed download whose file does NOT exist on disk
    let phantom_path = tmp.path().join("phantom_file.bin");

    let item = fluxa_common::DownloadItem {
        id: "dl-id-open-folder-test".to_string(),
        url: "https://example.com/phantom_file.bin".to_string(),
        final_url: None,
        mirrors: vec![],
        file_name: "phantom_file.bin".to_string(),
        dir: tmp.path().to_string_lossy().to_string(),
        size: Some(1024),
        downloaded: 1024,
        status: fluxa_common::DownloadStatus::Completed,
        kind: fluxa_common::DownloadKind::Https,
        mode: fluxa_common::StreamMode::Single,
        category_id: "other".to_string(),
        queue_id: None,
        max_connections: 1,
        speed_limit_bps: None,
        speed_bps: 0,
        eta_secs: None,
        created_at: 0,
        completed_at: Some(1),
        referer: None,
        user_agent: None,
        headers: Default::default(),
        etag: None,
        last_modified: None,
        checksum_algo: None,
        expected_checksum: None,
        computed_checksum: None,
        error: None,
        segments: vec![],
        post_action: fluxa_common::PostDownloadAction::None,
        tags: vec![],
        rating: 0,
        notes: String::new(),
        page_url: None,
        revision: 0,
        media_type: None,
        media_format_id: None,
        upload_speed_bps: None,
        peers: None,
    };

    mgr.db.upsert_download(&item, None).expect("insert completed item");

    // Send OpenFolder with download_id
    let result = mgr
        .handle_command(fluxa_common::CoreCommand::OpenFolder {
            path: phantom_path.to_string_lossy().to_string(),
            download_id: Some("dl-id-open-folder-test".to_string()),
        })
        .await;

    // Must return an error (file doesn't exist)
    assert!(
        result.is_err(),
        "OpenFolder on missing file must return Err; got: {result:?}"
    );

    // The download must have been updated with an error message
    let updated = mgr
        .db
        .list_downloads()
        .unwrap()
        .into_iter()
        .find(|d| d.id == "dl-id-open-folder-test")
        .expect("item still in db");

    assert!(
        updated.error.is_some(),
        "Completed download with missing file must have error set after OpenFolder"
    );
    assert!(
        updated.error.as_deref().unwrap_or("").contains("not found"),
        "Error message must mention 'not found'; got: {:?}",
        updated.error
    );
}


// ─── Test: Host validation returns specific error messages instead of generic mask ──────────────
#[test]
fn test_host_validation_returns_specific_error_messages() {
    use fluxa_host::validate_extension_message;

    // Bad filename with path traversal
    let bad_filename_msg = ExtensionToHostMessage::CaptureDownload {
        url: "https://example.com/file.mp4".into(),
        file_name: Some("../../etc/passwd".into()),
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
    let err = validate_extension_message(&bad_filename_msg).unwrap_err();
    assert!(
        err.to_string().contains("Invalid captured filename"),
        "Error message must contain 'Invalid captured filename', got: {err}"
    );

    // Bad URL
    let bad_url_msg = ExtensionToHostMessage::CaptureDownload {
        url: "javascript:alert(1)".into(),
        file_name: Some("test.mp4".into()),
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
    let err_url = validate_extension_message(&bad_url_msg).unwrap_err();
    assert!(
        err_url.to_string().contains("Invalid URL"),
        "Error message must contain 'Invalid URL', got: {err_url}"
    );
}
