//! SQLite WAL persistence, schema migrations, DPAPI credential encryption,
//! and portable mode detection.
//! Blueprint §8 & §11.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use fluxa_common::{
    brand::{APP_NAME, PORTABLE_FLAG_FILE},
    AppSettings, AuthCredentials, Category, ChecksumAlgo, ConflictPolicy, DailyStats, DownloadId,
    DownloadItem, DownloadKind, DownloadStatus, FinishScheduleAction, FluxaError, FluxaResult,
    ProxyConfig, QueueConfig, ScheduleConfig, SegmentRecord, SegmentView, SiteRule, StreamMode,
    ThemeMode,
};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// Per-download execution extras persisted alongside a download row (DB schema v3).
/// Sensitive fields (`proxy.password`, `auth`) are DPAPI-encrypted at rest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DownloadExecutionExtras {
    pub proxy: Option<ProxyConfig>,
    pub auth: Option<AuthCredentials>,
    pub ignore_tls_errors: bool,
    pub audio_only_format: Option<String>,
    pub subtitle_langs: Option<Vec<String>>,
    pub selected_file_indices: Option<Vec<usize>>,
    pub sequential_torrent: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredMediaOptions {
    #[serde(default)]
    audio_only_format: Option<String>,
    #[serde(default)]
    subtitle_langs: Option<Vec<String>>,
    #[serde(default)]
    selected_file_indices: Option<Vec<usize>>,
    #[serde(default)]
    sequential_torrent: Option<bool>,
}

/// Resolves the data directory given an executable parent directory, checking for `portable.flag`.
pub fn resolve_data_directory_for_exe(exe_dir: &Path) -> (PathBuf, bool) {
    if exe_dir.join(PORTABLE_FLAG_FILE).exists() {
        let portable_data = exe_dir.join("data");
        let _ = std::fs::create_dir_all(&portable_data);
        return (portable_data, true);
    }
    let base = dirs::data_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let app_dir = base.join(APP_NAME);
    let _ = std::fs::create_dir_all(&app_dir);
    (app_dir, false)
}

/// Determines whether portable mode is active (`portable.flag` next to executable)
/// or an explicit `FLUXA_DATA_DIR` environment override is provided,
/// and returns `(data_dir, is_portable)`.
pub fn resolve_data_directory() -> (PathBuf, bool) {
    if let Ok(dir_override) = std::env::var("FLUXA_DATA_DIR") {
        if !dir_override.trim().is_empty() {
            let p = PathBuf::from(dir_override.trim());
            let _ = std::fs::create_dir_all(&p);
            return (p, false);
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return resolve_data_directory_for_exe(dir);
        }
    }
    let base = dirs::data_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let app_dir = base.join(APP_NAME);
    let _ = std::fs::create_dir_all(&app_dir);
    (app_dir, false)
}

/// Encrypts sensitive strings (cookies, credentials) using Windows DPAPI (`CryptProtectData`)
/// so they are never persisted in plain text on disk (Blueprint §8 & §11).
/// On Windows, fails closed if `CryptProtectData` fails (never falls back to plaintext hex).
pub fn dpapi_encrypt_to_hex(plaintext: &str) -> FluxaResult<String> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

        let bytes = plaintext.as_bytes();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            pbData: bytes.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok != 0 && !out_blob.pbData.is_null() {
            let slice =
                unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
            let encoded = hex::encode(slice);
            unsafe {
                LocalFree(out_blob.pbData as *mut core::ffi::c_void);
            }
            return Ok(encoded);
        }
        Err(FluxaError::SecurityViolation(
            "Windows DPAPI CryptProtectData failed".into(),
        ))
    }
    #[cfg(not(windows))]
    {
        Ok(hex::encode(plaintext.as_bytes()))
    }
}

const DPAPI_PREFIX: &str = "dpapi:";

fn is_sensitive_header_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "authorization" | "cookie" | "proxy-authorization")
}

fn encrypt_secret_value(val: &str) -> FluxaResult<String> {
    if val.is_empty() || val.starts_with(DPAPI_PREFIX) {
        return Ok(val.to_string());
    }
    let hex_enc = dpapi_encrypt_to_hex(val)?;
    Ok(format!("{DPAPI_PREFIX}{hex_enc}"))
}

fn decrypt_secret_value(val: &str) -> String {
    if let Some(hex_enc) = val.strip_prefix(DPAPI_PREFIX) {
        dpapi_decrypt_from_hex(hex_enc).unwrap_or_default()
    } else {
        // Backward compatibility for legacy plaintext rows
        val.to_string()
    }
}

fn encrypt_proxy_for_db(proxy: &ProxyConfig) -> FluxaResult<ProxyConfig> {
    let mut cloned = proxy.clone();
    if let Some(ref pw) = cloned.password {
        if !pw.is_empty() {
            cloned.password = Some(encrypt_secret_value(pw)?);
        }
    }
    Ok(cloned)
}

fn decrypt_proxy_from_db(proxy: &mut ProxyConfig) {
    if let Some(ref pw) = proxy.password {
        proxy.password = Some(decrypt_secret_value(pw));
    }
}

fn encrypt_headers_for_db(headers: &BTreeMap<String, String>) -> FluxaResult<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (k, v) in headers {
        if is_sensitive_header_name(k) && !v.is_empty() {
            out.insert(k.clone(), encrypt_secret_value(v)?);
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    Ok(out)
}

fn decrypt_headers_from_db(headers: BTreeMap<String, String>) -> BTreeMap<String, String> {
    headers
        .into_iter()
        .map(|(k, v)| {
            if is_sensitive_header_name(&k) {
                (k, decrypt_secret_value(&v))
            } else {
                (k, v)
            }
        })
        .collect()
}

fn encrypt_url_password_for_db(raw_url: &str) -> FluxaResult<String> {
    if let Ok(mut parsed) = url::Url::parse(raw_url) {
        if matches!(
            parsed.scheme(),
            "http" | "https" | "ftp" | "ftps" | "sftp"
        ) {
            if let Some(pw) = parsed.password() {
                let decoded = percent_encoding::percent_decode_str(pw).decode_utf8_lossy();
                if !decoded.is_empty() && !decoded.starts_with(DPAPI_PREFIX) {
                    let enc = encrypt_secret_value(&decoded)?;
                    let _ = parsed.set_password(Some(&enc));
                    return Ok(parsed.to_string());
                }
            }
        }
    }
    Ok(raw_url.to_string())
}

fn decrypt_url_password_from_db(raw_url: &str) -> String {
    if let Ok(mut parsed) = url::Url::parse(raw_url) {
        if matches!(
            parsed.scheme(),
            "http" | "https" | "ftp" | "ftps" | "sftp"
        ) {
            if let Some(pw) = parsed.password() {
                let decoded = percent_encoding::percent_decode_str(pw).decode_utf8_lossy();
                if decoded.starts_with(DPAPI_PREFIX) {
                    let dec = decrypt_secret_value(&decoded);
                    let _ = parsed.set_password(Some(&dec));
                    return parsed.to_string();
                }
            }
        }
    }
    raw_url.to_string()
}

/// Decrypts hex-encoded DPAPI blob back to plaintext.
pub fn dpapi_decrypt_from_hex(hex_str: &str) -> Option<String> {
    if hex_str.is_empty() {
        return None;
    }
    let raw = hex::decode(hex_str).ok()?;
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        };

        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: raw.len() as u32,
            pbData: raw.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok != 0 && !out_blob.pbData.is_null() {
            let slice =
                unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) };
            let text = String::from_utf8_lossy(slice).into_owned();
            unsafe {
                LocalFree(out_blob.pbData as *mut core::ffi::c_void);
            }
            return Some(text);
        }
        None
    }
    #[cfg(not(windows))]
    {
        String::from_utf8(raw).ok()
    }
}

pub const CURRENT_DB_VERSION: u32 = 3;

#[derive(Debug)]
pub struct StorageDb {
    conn: Mutex<Connection>,
}

impl StorageDb {
    pub fn open(db_path: &Path) -> FluxaResult<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        if db_path.exists() {
            // Inspect existing database for user_version and legacy shape
            let check_conn = Connection::open(db_path).map_err(|e| FluxaError::Database(e.to_string()))?;
            let user_version: u32 = check_conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap_or(0);

            if user_version > CURRENT_DB_VERSION {
                return Err(FluxaError::Database(format!(
                    "Database user_version {user_version} is newer than supported version {CURRENT_DB_VERSION}"
                )));
            }

            if user_version == 0 {
                let table_count: i64 = check_conn
                    .query_row(
                        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);

                if table_count > 0 {
                    // Check if it's legacy-shaped
                    let has_downloads: bool = check_conn
                        .query_row(
                            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='downloads'",
                            [],
                            |r| r.get::<_, i64>(0).map(|c| c > 0),
                        )
                        .unwrap_or(false);

                    let is_legacy = if has_downloads {
                        let id_type: String = check_conn
                            .query_row(
                                "SELECT type FROM pragma_table_info('downloads') WHERE name = 'id'",
                                [],
                                |r| r.get(0),
                            )
                            .unwrap_or_default();

                        let has_domain_rules: bool = check_conn
                            .query_row(
                                "SELECT count(*) FROM pragma_table_info('categories') WHERE name = 'domain_rules'",
                                [],
                                |r| r.get::<_, i64>(0).map(|c| c > 0),
                            )
                            .unwrap_or(false);

                        id_type.to_ascii_uppercase().contains("INT") || !has_domain_rules
                    } else {
                        true
                    };

                    if is_legacy {
                        drop(check_conn);
                        let ts = chrono::Utc::now().format("%Y%m%d%H%M%S").to_string();
                        let file_name = db_path.file_name().and_then(|s| s.to_str()).unwrap_or("fluxa.db");
                        let parent = db_path.parent().unwrap_or_else(|| Path::new("."));
                        let backup_path = parent.join(format!("{}.legacy-{}", file_name, ts));
                        std::fs::rename(db_path, &backup_path)?;

                        let wal_path = parent.join(format!("{}-wal", file_name));
                        if wal_path.exists() {
                            let _ = std::fs::rename(&wal_path, parent.join(format!("{}.legacy-{}-wal", file_name, ts)));
                        }
                        let shm_path = parent.join(format!("{}-shm", file_name));
                        if shm_path.exists() {
                            let _ = std::fs::rename(&shm_path, parent.join(format!("{}.legacy-{}-shm", file_name, ts)));
                        }

                        crate::log_warn!(
                            "Detected legacy database schema at {}. Backed up to {} and creating fresh schema.",
                            db_path.display(),
                            backup_path.display()
                        );
                    }
                }
            }
        }

        let conn =
            Connection::open(db_path).map_err(|e| FluxaError::Database(e.to_string()))?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        Ok(db)
    }

    pub fn open_in_memory() -> FluxaResult<Self> {
        let conn =
            Connection::open_in_memory().map_err(|e| FluxaError::Database(e.to_string()))?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> FluxaResult<()> {
        let conn = self.conn.lock();
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA busy_timeout = 5000;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS downloads (
                id TEXT PRIMARY KEY,
                url TEXT NOT NULL,
                final_url TEXT,
                mirrors_json TEXT NOT NULL DEFAULT '[]',
                file_name TEXT NOT NULL,
                dir TEXT NOT NULL,
                size INTEGER,
                downloaded INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL,
                kind TEXT NOT NULL DEFAULT 'https',
                mode TEXT NOT NULL DEFAULT 'segmented',
                category_id TEXT NOT NULL,
                queue_id TEXT,
                max_connections INTEGER NOT NULL DEFAULT 8,
                speed_limit_bps INTEGER,
                created_at INTEGER NOT NULL,
                completed_at INTEGER,
                referer TEXT,
                user_agent TEXT,
                headers_json TEXT NOT NULL DEFAULT '{}',
                cookies_ref TEXT,
                etag TEXT,
                last_modified TEXT,
                checksum_algo TEXT,
                checksum TEXT,
                computed_checksum TEXT,
                error TEXT,
                post_action_json TEXT NOT NULL DEFAULT '{"type":"none"}',
                tags_json TEXT NOT NULL DEFAULT '[]',
                rating INTEGER NOT NULL DEFAULT 0,
                notes TEXT NOT NULL DEFAULT '',
                page_url TEXT,
                media_type TEXT,
                media_format_id TEXT,
                queue_position INTEGER,
                proxy_json TEXT,
                auth_enc TEXT,
                ignore_tls_errors INTEGER NOT NULL DEFAULT 0,
                media_options_json TEXT
            );

            CREATE TABLE IF NOT EXISTS segments (
                download_id TEXT NOT NULL,
                idx INTEGER NOT NULL,
                start INTEGER NOT NULL,
                end INTEGER NOT NULL,
                downloaded INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (download_id, idx),
                FOREIGN KEY (download_id) REFERENCES downloads(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS queues (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                max_parallel INTEGER NOT NULL DEFAULT 4,
                schedule_id TEXT,
                speed_limit INTEGER
            );

            CREATE TABLE IF NOT EXISTS schedules (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                start TEXT NOT NULL,
                stop TEXT,
                days TEXT NOT NULL DEFAULT '[0,1,2,3,4,5,6]',
                repeat INTEGER NOT NULL DEFAULT 1,
                action_on_finish TEXT NOT NULL DEFAULT '{"type":"none"}',
                speed_limit_during_bps INTEGER,
                enabled INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS categories (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                extensions TEXT NOT NULL,
                default_dir TEXT NOT NULL,
                color TEXT NOT NULL,
                domain_rules TEXT NOT NULL DEFAULT '[]'
            );

            CREATE TABLE IF NOT EXISTS site_rules (
                id TEXT PRIMARY KEY,
                pattern TEXT NOT NULL,
                headers_json TEXT NOT NULL DEFAULT '{}',
                max_connections INTEGER,
                user_agent TEXT,
                proxy TEXT,
                default_dir TEXT
            );

            CREATE TABLE IF NOT EXISTS deleted_history (
                id TEXT PRIMARY KEY,
                url TEXT NOT NULL,
                file_name TEXT NOT NULL,
                dir TEXT NOT NULL,
                size INTEGER,
                completed_at INTEGER,
                category_id TEXT NOT NULL
            );

            CREATE VIEW IF NOT EXISTS history AS
                SELECT id, url, file_name, dir, size, completed_at, category_id
                FROM downloads WHERE status = 'completed'
                UNION ALL
                SELECT id, url, file_name, dir, size, completed_at, category_id
                FROM deleted_history;

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS stats_daily (
                date TEXT PRIMARY KEY,
                bytes_down INTEGER NOT NULL DEFAULT 0,
                bytes_up INTEGER NOT NULL DEFAULT 0,
                downloads_count INTEGER NOT NULL DEFAULT 0
            );
            "#,
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;

        let cur_v: u32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap_or(0);

        if cur_v < 2 {
            let has_media_type: bool = conn
                .query_row(
                    "SELECT count(*) FROM pragma_table_info('downloads') WHERE name = 'media_type'",
                    [],
                    |r| r.get::<_, i64>(0).map(|c| c > 0),
                )
                .unwrap_or(false);
            if !has_media_type {
                conn.execute_batch("ALTER TABLE downloads ADD COLUMN media_type TEXT;")
                    .map_err(|e| FluxaError::Database(e.to_string()))?;
            }

            let has_media_format_id: bool = conn
                .query_row(
                    "SELECT count(*) FROM pragma_table_info('downloads') WHERE name = 'media_format_id'",
                    [],
                    |r| r.get::<_, i64>(0).map(|c| c > 0),
                )
                .unwrap_or(false);
            if !has_media_format_id {
                conn.execute_batch("ALTER TABLE downloads ADD COLUMN media_format_id TEXT;")
                    .map_err(|e| FluxaError::Database(e.to_string()))?;
            }
        }

        if cur_v < 3 {
            let v3_columns = [
                ("queue_position", "ALTER TABLE downloads ADD COLUMN queue_position INTEGER;"),
                ("proxy_json", "ALTER TABLE downloads ADD COLUMN proxy_json TEXT;"),
                ("auth_enc", "ALTER TABLE downloads ADD COLUMN auth_enc TEXT;"),
                (
                    "ignore_tls_errors",
                    "ALTER TABLE downloads ADD COLUMN ignore_tls_errors INTEGER NOT NULL DEFAULT 0;",
                ),
                (
                    "media_options_json",
                    "ALTER TABLE downloads ADD COLUMN media_options_json TEXT;",
                ),
            ];
            for (col_name, alter_sql) in v3_columns {
                let exists: bool = conn
                    .query_row(
                        "SELECT count(*) FROM pragma_table_info('downloads') WHERE name = ?1",
                        params![col_name],
                        |r| r.get::<_, i64>(0).map(|c| c > 0),
                    )
                    .unwrap_or(false);
                if !exists {
                    conn.execute_batch(alter_sql)
                        .map_err(|e| FluxaError::Database(e.to_string()))?;
                }
            }
        }

        conn.execute_batch(&format!("PRAGMA user_version = {CURRENT_DB_VERSION};"))
            .map_err(|e| FluxaError::Database(e.to_string()))?;

        // Normalize legacy mock-prefixed `cat-*` category IDs to canonical SQLite IDs
        let _ = conn.execute(
            "UPDATE downloads SET category_id = substr(category_id, 5) WHERE category_id LIKE 'cat-%'",
            [],
        );

        drop(conn);
        self.seed_defaults()?;
        Ok(())
    }

    fn seed_defaults(&self) -> FluxaResult<()> {
        let default_dl_dir = dirs::download_dir()
            .unwrap_or_else(|| PathBuf::from("C:\\Downloads"))
            .to_string_lossy()
            .into_owned();

        let existing_cats = self.list_categories()?;
        if existing_cats.is_empty() {
            let defaults = vec![
                Category {
                    id: "compressed".into(),
                    name: "Compressed".into(),
                    extensions: vec![
                        "zip".into(),
                        "rar".into(),
                        "7z".into(),
                        "tar".into(),
                        "gz".into(),
                        "bz2".into(),
                        "xz".into(),
                    ],
                    default_dir: format!("{default_dl_dir}\\Compressed"),
                    color: "#7C5CFF".into(),
                    domain_rules: Vec::new(),
                },
                Category {
                    id: "documents".into(),
                    name: "Documents".into(),
                    extensions: vec![
                        "pdf".into(),
                        "doc".into(),
                        "docx".into(),
                        "xls".into(),
                        "xlsx".into(),
                        "ppt".into(),
                        "pptx".into(),
                        "txt".into(),
                        "epub".into(),
                    ],
                    default_dir: format!("{default_dl_dir}\\Documents"),
                    color: "#22D3EE".into(),
                    domain_rules: Vec::new(),
                },
                Category {
                    id: "music".into(),
                    name: "Music".into(),
                    extensions: vec![
                        "mp3".into(),
                        "flac".into(),
                        "wav".into(),
                        "m4a".into(),
                        "aac".into(),
                        "ogg".into(),
                        "opus".into(),
                    ],
                    default_dir: format!("{default_dl_dir}\\Music"),
                    color: "#34D399".into(),
                    domain_rules: Vec::new(),
                },
                Category {
                    id: "video".into(),
                    name: "Video".into(),
                    extensions: vec![
                        "mp4".into(),
                        "mkv".into(),
                        "webm".into(),
                        "avi".into(),
                        "mov".into(),
                        "ts".into(),
                        "m3u8".into(),
                    ],
                    default_dir: format!("{default_dl_dir}\\Video"),
                    color: "#F472B6".into(),
                    domain_rules: Vec::new(),
                },
                Category {
                    id: "programs".into(),
                    name: "Programs".into(),
                    extensions: vec![
                        "exe".into(),
                        "msi".into(),
                        "msix".into(),
                        "iso".into(),
                        "dmg".into(),
                    ],
                    default_dir: format!("{default_dl_dir}\\Programs"),
                    color: "#FBBF24".into(),
                    domain_rules: Vec::new(),
                },
                Category {
                    id: "torrents".into(),
                    name: "Torrents".into(),
                    extensions: vec!["torrent".into()],
                    default_dir: format!("{default_dl_dir}\\Torrents"),
                    color: "#A78BFA".into(),
                    domain_rules: Vec::new(),
                },
                Category {
                    id: "other".into(),
                    name: "Other".into(),
                    extensions: Vec::new(),
                    default_dir: default_dl_dir.clone(),
                    color: "#9AA3B8".into(),
                    domain_rules: Vec::new(),
                },
            ];
            for cat in defaults {
                self.upsert_category(&cat)?;
            }
        }

        let existing_queues = self.list_queues()?;
        if existing_queues.is_empty() {
            self.upsert_queue(&QueueConfig {
                id: "main".into(),
                name: "Main Queue".into(),
                max_parallel: 4,
                schedule_id: None,
                speed_limit_bps: None,
            })?;
            self.upsert_queue(&QueueConfig {
                id: "night".into(),
                name: "Night Queue".into(),
                max_parallel: 2,
                schedule_id: Some("night-schedule".into()),
                speed_limit_bps: None,
            })?;
        }

        let existing_schedules = self.list_schedules()?;
        if existing_schedules.is_empty() {
            self.upsert_schedule(&ScheduleConfig {
                id: "night-schedule".into(),
                name: "Off-Hours Batch (01:00 - 06:00)".into(),
                start_time: "01:00".into(),
                stop_time: Some("06:00".into()),
                days_of_week: vec![0, 1, 2, 3, 4, 5, 6],
                repeat: true,
                action_on_finish: FinishScheduleAction::None,
                speed_limit_during_bps: None,
                enabled: false,
            })?;
        }

        Ok(())
    }

    /// Constructs the initial seeded default `AppSettings`.
    /// Used when the DB has no settings stored or when recovering from errors.
    pub fn default_settings() -> AppSettings {
        let default_dir = dirs::download_dir()
            .unwrap_or_else(|| PathBuf::from("C:\\Downloads"))
            .to_string_lossy()
            .into_owned();

        AppSettings {
            default_download_dir: default_dir,
            default_connections: 8,
            max_global_connections: 64,
            global_speed_limit_bps: None,
            speed_limiter_enabled: false,
            time_of_day_speed_rule: None,
            theme: ThemeMode::Dark,
            compact_density: false,
            reduce_motion: false,
            close_to_tray: true,
            start_minimized: false,
            clipboard_monitor: true,
            show_mini_widget: false,
            prevent_sleep_while_downloading: true,
            write_mark_of_the_web: true,
            antivirus_enabled: false,
            antivirus_command: String::new(),
            sound_on_complete: true,
            toast_on_complete: true,
            weekly_update_check: true,
            conflict_policy: ConflictPolicy::Rename,
            proxy: ProxyConfig::default(),
            language: "en".into(),
            onboarding_completed: false,
            torrent_seeding_ratio_limit: Some(100),
            torrent_seeding_minutes_limit: Some(60),
            max_network_retries: 5,
            default_queue_id: "main".into(),
            default_post_queue_action: FinishScheduleAction::None,
            yt_dlp_path: None,
            ffmpeg_path: None,
            temp_dir: String::new(),
        }
    }

    pub fn load_settings(&self) -> FluxaResult<AppSettings> {
        let conn = self.conn.lock();
        let json_opt: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'app_settings'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| FluxaError::Database(e.to_string()))?;

        if let Some(json_str) = json_opt {
            if let Ok(mut parsed) = serde_json::from_str::<AppSettings>(&json_str) {
                decrypt_proxy_from_db(&mut parsed.proxy);
                return Ok(parsed);
            }
        }

        Ok(Self::default_settings())
    }

    pub fn save_settings(&self, settings: &AppSettings) -> FluxaResult<()> {
        let mut to_store = settings.clone();
        to_store.proxy = encrypt_proxy_for_db(&settings.proxy)?;
        let json_str = serde_json::to_string(&to_store)
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('app_settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![json_str],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn upsert_download(
        &self,
        item: &DownloadItem,
        raw_cookies: Option<&str>,
    ) -> FluxaResult<()> {
        let enc_mirrors: Vec<String> = item
            .mirrors
            .iter()
            .map(|m| encrypt_url_password_for_db(m))
            .collect::<FluxaResult<Vec<String>>>()?;
        let mirrors_json = serde_json::to_string(&enc_mirrors).unwrap_or_else(|_| "[]".into());
        let enc_headers = encrypt_headers_for_db(&item.headers)?;
        let headers_json = serde_json::to_string(&enc_headers).unwrap_or_else(|_| "{}".into());
        let enc_url = encrypt_url_password_for_db(&item.url)?;
        let enc_final_url = match item.final_url.as_deref() {
            Some(u) => Some(encrypt_url_password_for_db(u)?),
            None => None,
        };
        let post_json =
            serde_json::to_string(&item.post_action).unwrap_or_else(|_| "{\"type\":\"none\"}".into());
        let tags_json = serde_json::to_string(&item.tags).unwrap_or_else(|_| "[]".into());
        let cookies_encrypted = match raw_cookies {
            Some(c) => Some(dpapi_encrypt_to_hex(c)?),
            None => None,
        };
        let mode_str = match item.mode {
            StreamMode::Segmented => "segmented",
            StreamMode::Single => "single",
            StreamMode::Chunked => "chunked",
        };

        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO downloads (
                id, url, final_url, mirrors_json, file_name, dir, size, downloaded,
                status, kind, mode, category_id, queue_id, max_connections, speed_limit_bps,
                created_at, completed_at, referer, user_agent, headers_json, cookies_ref,
                etag, last_modified, checksum_algo, checksum, computed_checksum, error,
                post_action_json, tags_json, rating, notes, page_url, media_type, media_format_id
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                ?16, ?17, ?18, ?19, ?20, COALESCE(?21, (SELECT cookies_ref FROM downloads WHERE id = ?1)),
                ?22, ?23, ?24, ?25, ?26, ?27,
                ?28, ?29, ?30, ?31, ?32, ?33, ?34
            )
            ON CONFLICT(id) DO UPDATE SET
                url = excluded.url,
                final_url = excluded.final_url,
                mirrors_json = excluded.mirrors_json,
                file_name = excluded.file_name,
                dir = excluded.dir,
                size = excluded.size,
                downloaded = excluded.downloaded,
                status = excluded.status,
                kind = excluded.kind,
                mode = excluded.mode,
                category_id = excluded.category_id,
                queue_id = excluded.queue_id,
                max_connections = excluded.max_connections,
                speed_limit_bps = excluded.speed_limit_bps,
                completed_at = excluded.completed_at,
                referer = excluded.referer,
                user_agent = excluded.user_agent,
                headers_json = excluded.headers_json,
                cookies_ref = COALESCE(excluded.cookies_ref, downloads.cookies_ref),
                etag = excluded.etag,
                last_modified = excluded.last_modified,
                checksum_algo = excluded.checksum_algo,
                checksum = excluded.checksum,
                computed_checksum = excluded.computed_checksum,
                error = excluded.error,
                post_action_json = excluded.post_action_json,
                tags_json = excluded.tags_json,
                rating = excluded.rating,
                notes = excluded.notes,
                page_url = excluded.page_url,
                media_type = excluded.media_type,
                media_format_id = excluded.media_format_id
            "#,
            params![
                item.id,
                enc_url,
                enc_final_url,
                mirrors_json,
                item.file_name,
                item.dir,
                item.size.map(|s| s as i64),
                item.downloaded as i64,
                item.status.as_str(),
                item.kind.as_str(),
                mode_str,
                item.category_id,
                item.queue_id,
                item.max_connections as i64,
                item.speed_limit_bps.map(|s| s as i64),
                item.created_at,
                item.completed_at,
                item.referer,
                item.user_agent,
                headers_json,
                cookies_encrypted,
                item.etag,
                item.last_modified,
                item.checksum_algo.map(|a| a.as_str()),
                item.expected_checksum,
                item.computed_checksum,
                item.error,
                post_json,
                tags_json,
                item.rating as i64,
                item.notes,
                item.page_url,
                item.media_type,
                item.media_format_id,
            ],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn load_decrypted_cookies(&self, id: &DownloadId) -> Option<String> {
        let conn = self.conn.lock();
        let hex_opt: Option<Option<String>> = conn
            .query_row(
                "SELECT cookies_ref FROM downloads WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .ok()?;
        hex_opt.flatten().and_then(|h| dpapi_decrypt_from_hex(&h))
    }

    /// Saves per-download execution extras (proxy, auth, TLS override, media/torrent options)
    /// in the v3 columns of `downloads`. Sensitive fields are DPAPI-encrypted at rest.
    pub fn save_download_extras(
        &self,
        id: &DownloadId,
        extras: &DownloadExecutionExtras,
    ) -> FluxaResult<()> {
        let proxy_json = match extras.proxy.as_ref() {
            Some(p) => {
                let enc = encrypt_proxy_for_db(p)?;
                Some(serde_json::to_string(&enc).map_err(|e| FluxaError::Database(e.to_string()))?)
            }
            None => None,
        };
        let auth_enc = match extras.auth.as_ref() {
            Some(a) => {
                let raw =
                    serde_json::to_string(a).map_err(|e| FluxaError::Database(e.to_string()))?;
                Some(dpapi_encrypt_to_hex(&raw)?)
            }
            None => None,
        };
        let media_opts = StoredMediaOptions {
            audio_only_format: extras.audio_only_format.clone(),
            subtitle_langs: extras.subtitle_langs.clone(),
            selected_file_indices: extras.selected_file_indices.clone(),
            sequential_torrent: extras.sequential_torrent,
        };
        let media_options_json = if media_opts.audio_only_format.is_none()
            && media_opts.subtitle_langs.is_none()
            && media_opts.selected_file_indices.is_none()
            && media_opts.sequential_torrent.is_none()
        {
            None
        } else {
            Some(
                serde_json::to_string(&media_opts)
                    .map_err(|e| FluxaError::Database(e.to_string()))?,
            )
        };

        let conn = self.conn.lock();
        conn.execute(
            "UPDATE downloads
             SET proxy_json = ?2,
                 auth_enc = ?3,
                 ignore_tls_errors = ?4,
                 media_options_json = ?5
             WHERE id = ?1",
            params![
                id,
                proxy_json,
                auth_enc,
                i64::from(extras.ignore_tls_errors),
                media_options_json,
            ],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    /// Loads per-download execution extras (decrypting proxy password and auth credentials).
    pub fn load_download_extras(&self, id: &DownloadId) -> FluxaResult<DownloadExecutionExtras> {
        type RawExtrasRow = (Option<String>, Option<String>, i64, Option<String>);
        let conn = self.conn.lock();
        let row: Option<RawExtrasRow> = conn
            .query_row(
                "SELECT proxy_json, auth_enc, COALESCE(ignore_tls_errors, 0), media_options_json
                 FROM downloads WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| FluxaError::Database(e.to_string()))?;

        let Some((proxy_json, auth_enc, ignore_tls, media_json)) = row else {
            return Ok(DownloadExecutionExtras::default());
        };

        let proxy = proxy_json.and_then(|s| {
            serde_json::from_str::<ProxyConfig>(&s).ok().map(|mut p| {
                decrypt_proxy_from_db(&mut p);
                p
            })
        });
        let auth = auth_enc
            .and_then(|h| dpapi_decrypt_from_hex(&h))
            .and_then(|raw| serde_json::from_str::<AuthCredentials>(&raw).ok());
        let media = media_json
            .and_then(|s| serde_json::from_str::<StoredMediaOptions>(&s).ok())
            .unwrap_or_default();

        Ok(DownloadExecutionExtras {
            proxy,
            auth,
            ignore_tls_errors: ignore_tls != 0,
            audio_only_format: media.audio_only_format,
            subtitle_langs: media.subtitle_langs,
            selected_file_indices: media.selected_file_indices,
            sequential_torrent: media.sequential_torrent,
        })
    }

    pub fn delete_segments(&self, download_id: &DownloadId) -> FluxaResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM segments WHERE download_id = ?1",
            params![download_id],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn save_segments(&self, download_id: &DownloadId, segments: &[SegmentRecord]) -> FluxaResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn
            .transaction()
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        tx.execute(
            "DELETE FROM segments WHERE download_id = ?1",
            params![download_id],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;

        for seg in segments {
            tx.execute(
                "INSERT INTO segments (download_id, idx, start, end, downloaded)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    download_id,
                    seg.idx as i64,
                    seg.start as i64,
                    seg.end as i64,
                    seg.downloaded as i64
                ],
            )
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        }
        let total_dl: u64 = segments.iter().map(|s| s.downloaded).sum();
        tx.execute(
            "UPDATE downloads SET downloaded = ?2 WHERE id = ?1",
            params![download_id, total_dl as i64],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;

        tx.commit()
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn load_segments(&self, download_id: &DownloadId) -> FluxaResult<Vec<SegmentRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT idx, start, end, downloaded
                 FROM segments WHERE download_id = ?1 ORDER BY start ASC",
            )
            .map_err(|e| FluxaError::Database(e.to_string()))?;

        let rows = stmt
            .query_map(params![download_id], |r| {
                Ok(SegmentRecord {
                    download_id: download_id.clone(),
                    idx: r.get::<_, i64>(0)? as u32,
                    start: r.get::<_, i64>(1)? as u64,
                    end: r.get::<_, i64>(2)? as u64,
                    downloaded: r.get::<_, i64>(3)? as u64,
                })
            })
            .map_err(|e| FluxaError::Database(e.to_string()))?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| FluxaError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    const DOWNLOAD_SELECT_COLS: &'static str = r#"
        id, url, final_url, mirrors_json, file_name, dir, size, downloaded,
        status, kind, mode, category_id, queue_id, max_connections, speed_limit_bps,
        created_at, completed_at, referer, user_agent, headers_json,
        etag, last_modified, checksum_algo, checksum, computed_checksum, error,
        post_action_json, tags_json, rating, notes, page_url, media_type, media_format_id
    "#;

    fn row_to_download_item(r: &rusqlite::Row<'_>) -> rusqlite::Result<DownloadItem> {
        let id: String = r.get(0)?;
        let mirrors_s: String = r.get(3)?;
        let headers_s: String = r.get(19)?;
        let post_s: String = r.get(26)?;
        let tags_s: String = r.get(27)?;
        let mode_s: String = r.get(10)?;
        let mode = match mode_s.as_str() {
            "single" => StreamMode::Single,
            "chunked" => StreamMode::Chunked,
            _ => StreamMode::Segmented,
        };
        let algo_s: Option<String> = r.get(22)?;
        let raw_final_url: Option<String> = r.get(2)?;
        let dec_mirrors: Vec<String> = serde_json::from_str::<Vec<String>>(&mirrors_s)
            .unwrap_or_default()
            .into_iter()
            .map(|m| decrypt_url_password_from_db(&m))
            .collect();
        Ok(DownloadItem {
            id,
            url: decrypt_url_password_from_db(&r.get::<_, String>(1)?),
            final_url: raw_final_url.map(|u| decrypt_url_password_from_db(&u)),
            mirrors: dec_mirrors,
            file_name: r.get(4)?,
            dir: r.get(5)?,
            size: r.get::<_, Option<i64>>(6)?.map(|v| v as u64),
            downloaded: r.get::<_, i64>(7)? as u64,
            status: DownloadStatus::from_db(&r.get::<_, String>(8)?),
            kind: DownloadKind::from_db(&r.get::<_, String>(9)?),
            mode,
            category_id: r.get(11)?,
            queue_id: r.get(12)?,
            max_connections: r.get::<_, i64>(13)? as u8,
            speed_limit_bps: r.get::<_, Option<i64>>(14)?.map(|v| v as u64),
            speed_bps: 0,
            eta_secs: None,
            created_at: r.get(15)?,
            completed_at: r.get(16)?,
            referer: r.get(17)?,
            user_agent: r.get(18)?,
            headers: decrypt_headers_from_db(
                serde_json::from_str::<BTreeMap<String, String>>(&headers_s).unwrap_or_default(),
            ),
            etag: r.get(20)?,
            last_modified: r.get(21)?,
            checksum_algo: algo_s.as_deref().and_then(ChecksumAlgo::from_db),
            expected_checksum: r.get(23)?,
            computed_checksum: r.get(24)?,
            error: r.get(25)?,
            segments: Vec::new(),
            post_action: serde_json::from_str(&post_s).unwrap_or_default(),
            tags: serde_json::from_str(&tags_s).unwrap_or_default(),
            rating: r.get::<_, i64>(28)? as u8,
            notes: r.get(29)?,
            page_url: r.get(30)?,
            revision: 0,
            media_type: r.get(31)?,
            media_format_id: r.get(32)?,
            upload_speed_bps: None,
            peers: None,
        })
    }

    fn populate_segments(&self, items: &mut [DownloadItem]) {
        for item in items {
            if let Ok(segs) = self.load_segments(&item.id) {
                item.segments = segs
                    .into_iter()
                    .map(|s| SegmentView {
                        idx: s.idx,
                        start: s.start,
                        end: s.end,
                        downloaded: s.downloaded,
                        active: false,
                        speed_bps: 0,
                    })
                    .collect();
            }
        }
    }

    /// Fast indexed primary-key lookup returning only `(queue_id, created_at)` without
    /// scanning the table or decrypting headers/URLs.
    pub fn get_download_queue_and_created_at(
        &self,
        id: &DownloadId,
    ) -> FluxaResult<Option<(Option<String>, i64)>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT queue_id, created_at FROM downloads WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| FluxaError::Database(e.to_string()))
    }

    /// Targeted primary-key lookup for a single download (plus its persisted segments).
    pub fn get_download(&self, id: &DownloadId) -> FluxaResult<Option<DownloadItem>> {
        let sql = format!("SELECT {} FROM downloads WHERE id = ?1", Self::DOWNLOAD_SELECT_COLS);
        let item_opt = {
            let conn = self.conn.lock();
            conn.query_row(&sql, params![id], Self::row_to_download_item)
                .optional()
                .map_err(|e| FluxaError::Database(e.to_string()))?
        };
        let mut item = match item_opt {
            Some(i) => i,
            None => return Ok(None),
        };
        self.populate_segments(std::slice::from_mut(&mut item));
        Ok(Some(item))
    }

    /// Lists downloads belonging to `queue_id` in strict FIFO execution order:
    /// explicit `queue_position ASC` first (from `ReorderQueue`), then `created_at ASC`.
    pub fn list_downloads_for_queue_fifo(&self, queue_id: &str) -> FluxaResult<Vec<DownloadItem>> {
        let sql = format!(
            "SELECT {} FROM downloads WHERE queue_id = ?1 ORDER BY COALESCE(queue_position, 2147483647) ASC, created_at ASC",
            Self::DOWNLOAD_SELECT_COLS
        );
        let mut items = {
            let conn = self.conn.lock();
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| FluxaError::Database(e.to_string()))?;
            let rows = stmt
                .query_map(params![queue_id], Self::row_to_download_item)
                .map_err(|e| FluxaError::Database(e.to_string()))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(|e| FluxaError::Database(e.to_string()))?);
            }
            out
        };
        self.populate_segments(&mut items);
        Ok(items)
    }

    pub fn list_downloads(&self) -> FluxaResult<Vec<DownloadItem>> {
        let sql = format!(
            "SELECT {} FROM downloads ORDER BY created_at DESC",
            Self::DOWNLOAD_SELECT_COLS
        );
        let mut items = {
            let conn = self.conn.lock();
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| FluxaError::Database(e.to_string()))?;
            let rows = stmt
                .query_map([], Self::row_to_download_item)
                .map_err(|e| FluxaError::Database(e.to_string()))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(|e| FluxaError::Database(e.to_string()))?);
            }
            out
        };
        self.populate_segments(&mut items);
        Ok(items)
    }

    pub fn delete_download(&self, id: &DownloadId) -> FluxaResult<()> {
        let conn = self.conn.lock();
        // Preserve completed downloads in `deleted_history` so the `history` view keeps them
        let _ = conn.execute(
            r#"
            INSERT OR IGNORE INTO deleted_history (id, url, file_name, dir, size, completed_at, category_id)
            SELECT id, url, file_name, dir, size, completed_at, category_id
            FROM downloads WHERE id = ?1 AND status = 'completed'
            "#,
            params![id],
        );
        conn.execute("DELETE FROM downloads WHERE id = ?1", params![id])
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn list_categories(&self) -> FluxaResult<Vec<Category>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, name, extensions, default_dir, color, domain_rules FROM categories",
            )
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                let ext_s: String = r.get(2)?;
                let dom_s: String = r.get(5)?;
                Ok(Category {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    extensions: serde_json::from_str(&ext_s).unwrap_or_default(),
                    default_dir: r.get(3)?,
                    color: r.get(4)?,
                    domain_rules: serde_json::from_str(&dom_s).unwrap_or_default(),
                })
            })
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| FluxaError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn upsert_category(&self, cat: &Category) -> FluxaResult<()> {
        let ext_s = serde_json::to_string(&cat.extensions).unwrap_or_else(|_| "[]".into());
        let dom_s = serde_json::to_string(&cat.domain_rules).unwrap_or_else(|_| "[]".into());
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO categories (id, name, extensions, default_dir, color, domain_rules)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               extensions = excluded.extensions,
               default_dir = excluded.default_dir,
               color = excluded.color,
               domain_rules = excluded.domain_rules",
            params![cat.id, cat.name, ext_s, cat.default_dir, cat.color, dom_s],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn delete_category(&self, id: &str) -> FluxaResult<()> {
        if id == "other" {
            return Err(FluxaError::Protocol(
                "Default 'other' category cannot be deleted".into(),
            ));
        }
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE downloads SET category_id = 'other' WHERE category_id = ?1",
            params![id],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        conn.execute("DELETE FROM categories WHERE id = ?1", params![id])
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn list_queues(&self) -> FluxaResult<Vec<QueueConfig>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT id, name, max_parallel, schedule_id, speed_limit FROM queues")
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(QueueConfig {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    max_parallel: r.get::<_, i64>(2)? as u8,
                    schedule_id: r.get(3)?,
                    speed_limit_bps: r.get::<_, Option<i64>>(4)?.map(|v| v as u64),
                })
            })
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| FluxaError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn upsert_queue(&self, q: &QueueConfig) -> FluxaResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO queues (id, name, max_parallel, schedule_id, speed_limit)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               max_parallel = excluded.max_parallel,
               schedule_id = excluded.schedule_id,
               speed_limit = excluded.speed_limit",
            params![
                q.id,
                q.name,
                q.max_parallel as i64,
                q.schedule_id,
                q.speed_limit_bps.map(|v| v as i64)
            ],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn delete_queue(&self, id: &str) -> FluxaResult<()> {
        if id == "main" {
            return Err(FluxaError::Protocol("Main Queue cannot be deleted".into()));
        }
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE downloads SET queue_id = 'main' WHERE queue_id = ?1",
            params![id],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        conn.execute("DELETE FROM queues WHERE id = ?1", params![id])
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn move_download_to_queue(&self, id: &DownloadId, queue_id: &str) -> FluxaResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE downloads SET queue_id = ?1, queue_position = NULL WHERE id = ?2",
            params![queue_id, id],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn reorder_queue(&self, queue_id: &str, ordered_ids: &[DownloadId]) -> FluxaResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn
            .transaction()
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        for (idx, id) in ordered_ids.iter().enumerate() {
            tx.execute(
                "UPDATE downloads SET queue_position = ?1 WHERE id = ?2 AND queue_id = ?3",
                params![idx as i64, id, queue_id],
            )
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        }
        tx.commit()
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn list_schedules(&self) -> FluxaResult<Vec<ScheduleConfig>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, name, start, stop, days, repeat, action_on_finish, speed_limit_during_bps, enabled FROM schedules",
            )
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                let days_s: String = r.get(4)?;
                let act_s: String = r.get(6)?;
                Ok(ScheduleConfig {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    start_time: r.get(2)?,
                    stop_time: r.get(3)?,
                    days_of_week: serde_json::from_str(&days_s).unwrap_or_default(),
                    repeat: r.get::<_, i64>(5)? != 0,
                    action_on_finish: serde_json::from_str(&act_s).unwrap_or_default(),
                    speed_limit_during_bps: r.get::<_, Option<i64>>(7)?.map(|v| v as u64),
                    enabled: r.get::<_, i64>(8)? != 0,
                })
            })
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| FluxaError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn upsert_schedule(&self, s: &ScheduleConfig) -> FluxaResult<()> {
        let days_s = serde_json::to_string(&s.days_of_week).unwrap_or_else(|_| "[]".into());
        let act_s = serde_json::to_string(&s.action_on_finish)
            .unwrap_or_else(|_| "{\"type\":\"none\"}".into());
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO schedules (id, name, start, stop, days, repeat, action_on_finish, speed_limit_during_bps, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               start = excluded.start,
               stop = excluded.stop,
               days = excluded.days,
               repeat = excluded.repeat,
               action_on_finish = excluded.action_on_finish,
               speed_limit_during_bps = excluded.speed_limit_during_bps,
               enabled = excluded.enabled",
            params![
                s.id,
                s.name,
                s.start_time,
                s.stop_time,
                days_s,
                i64::from(s.repeat),
                act_s,
                s.speed_limit_during_bps.map(|v| v as i64),
                i64::from(s.enabled),
            ],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn delete_schedule(&self, id: &str) -> FluxaResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE queues SET schedule_id = NULL WHERE schedule_id = ?1",
            params![id],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        conn.execute("DELETE FROM schedules WHERE id = ?1", params![id])
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn list_site_rules(&self) -> FluxaResult<Vec<SiteRule>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, pattern, headers_json, max_connections, user_agent, proxy, default_dir FROM site_rules",
            )
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                let hdr_s: String = r.get(2)?;
                let proxy_s: Option<String> = r.get(5)?;
                Ok(SiteRule {
                    id: r.get(0)?,
                    domain_pattern: r.get(1)?,
                    headers: decrypt_headers_from_db(
                        serde_json::from_str(&hdr_s).unwrap_or_default(),
                    ),
                    max_connections: r.get::<_, Option<i64>>(3)?.map(|v| v as u8),
                    user_agent: r.get(4)?,
                    proxy: proxy_s.and_then(|s| {
                        serde_json::from_str::<ProxyConfig>(&s).ok().map(|mut p| {
                            decrypt_proxy_from_db(&mut p);
                            p
                        })
                    }),
                    default_dir: r.get(6)?,
                })
            })
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| FluxaError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn upsert_site_rule(&self, rule: &SiteRule) -> FluxaResult<()> {
        let enc_headers = encrypt_headers_for_db(&rule.headers)?;
        let hdr_s = serde_json::to_string(&enc_headers).unwrap_or_else(|_| "{}".into());
        let enc_proxy = match rule.proxy.as_ref() {
            Some(p) => Some(encrypt_proxy_for_db(p)?),
            None => None,
        };
        let proxy_s = enc_proxy
            .as_ref()
            .and_then(|p| serde_json::to_string(p).ok());
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO site_rules (id, pattern, headers_json, max_connections, user_agent, proxy, default_dir)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
               pattern = excluded.pattern,
               headers_json = excluded.headers_json,
               max_connections = excluded.max_connections,
               user_agent = excluded.user_agent,
               proxy = excluded.proxy,
               default_dir = excluded.default_dir",
            params![
                rule.id,
                rule.domain_pattern,
                hdr_s,
                rule.max_connections.map(|v| v as i64),
                rule.user_agent,
                proxy_s,
                rule.default_dir,
            ],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn delete_site_rule(&self, id: &str) -> FluxaResult<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM site_rules WHERE id = ?1", params![id])
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn record_daily_stats(
        &self,
        date_yyyy_mm_dd: &str,
        bytes_down_delta: u64,
        bytes_up_delta: u64,
        completed_delta: u32,
    ) -> FluxaResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO stats_daily (date, bytes_down, bytes_up, downloads_count)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(date) DO UPDATE SET
               bytes_down = stats_daily.bytes_down + excluded.bytes_down,
               bytes_up = stats_daily.bytes_up + excluded.bytes_up,
               downloads_count = stats_daily.downloads_count + excluded.downloads_count",
            params![
                date_yyyy_mm_dd,
                bytes_down_delta as i64,
                bytes_up_delta as i64,
                completed_delta as i64
            ],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn upsert_daily_stats(&self, stat: &DailyStats) -> FluxaResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO stats_daily (date, bytes_down, bytes_up, downloads_count)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(date) DO UPDATE SET
               bytes_down = excluded.bytes_down,
               bytes_up = excluded.bytes_up,
               downloads_count = excluded.downloads_count",
            params![
                stat.date,
                stat.bytes_down as i64,
                stat.bytes_up as i64,
                stat.downloads_count as i64,
            ],
        )
        .map_err(|e| FluxaError::Database(e.to_string()))?;
        Ok(())
    }

    pub fn list_daily_stats(&self) -> FluxaResult<Vec<DailyStats>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT date, bytes_down, bytes_up, downloads_count FROM stats_daily ORDER BY date DESC LIMIT 90",
            )
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(DailyStats {
                    date: r.get(0)?,
                    bytes_down: r.get::<_, i64>(1)? as u64,
                    bytes_up: r.get::<_, i64>(2)? as u64,
                    downloads_count: r.get::<_, i64>(3)? as u32,
                })
            })
            .map_err(|e| FluxaError::Database(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| FluxaError::Database(e.to_string()))?);
        }
        Ok(out)
    }

    /// Global search across download filenames, URLs, tags, notes, and ratings (Blueprint §5 & Phase 8).
    pub fn search_downloads(&self, query: &str) -> FluxaResult<Vec<DownloadItem>> {
        let q = query.trim().to_ascii_lowercase();
        let all = self.list_downloads()?;
        if q.is_empty() {
            return Ok(all);
        }
        Ok(all
            .into_iter()
            .filter(|d| {
                d.file_name.to_ascii_lowercase().contains(&q)
                    || d.url.to_ascii_lowercase().contains(&q)
                    || d.notes.to_ascii_lowercase().contains(&q)
                    || d.tags.iter().any(|t| t.to_ascii_lowercase().contains(&q))
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluxa_common::PostDownloadAction;

    #[test]
    fn dpapi_roundtrip_never_stores_plaintext() {
        let secret = "session=super_secret_cookie_value_123";
        let enc = dpapi_encrypt_to_hex(secret).unwrap();
        assert!(!enc.contains("super_secret"));
        let dec = dpapi_decrypt_from_hex(&enc).unwrap();
        assert_eq!(dec, secret);
    }

    #[test]
    fn sqlite_schema_seeds_and_persists_segments_and_history() {
        let db = StorageDb::open_in_memory().unwrap();
        assert_eq!(db.list_categories().unwrap().len(), 7);
        assert_eq!(db.list_queues().unwrap().len(), 2);

        let item = DownloadItem {
            id: "dl-test-1".into(),
            url: "https://example.com/archive.zip".into(),
            final_url: None,
            mirrors: Vec::new(),
            file_name: "archive.zip".into(),
            dir: "C:\\Downloads".into(),
            size: Some(1000),
            downloaded: 500,
            status: DownloadStatus::Paused,
            kind: DownloadKind::Https,
            mode: StreamMode::Segmented,
            category_id: "compressed".into(),
            queue_id: Some("main".into()),
            max_connections: 8,
            speed_limit_bps: None,
            speed_bps: 0,
            eta_secs: None,
            created_at: 1000,
            completed_at: None,
            referer: None,
            user_agent: None,
            headers: BTreeMap::new(),
            etag: Some("\"v1\"".into()),
            last_modified: None,
            checksum_algo: None,
            expected_checksum: None,
            computed_checksum: None,
            error: None,
            segments: Vec::new(),
            post_action: PostDownloadAction::None,
            tags: vec!["linux".into()],
            rating: 5,
            notes: "important release".into(),
            page_url: None,
            revision: 0,
            media_type: None,
            media_format_id: None,
            upload_speed_bps: None,
            peers: None,
        };

        db.upsert_download(&item, Some("auth=tok123")).unwrap();
        assert_eq!(
            db.load_decrypted_cookies(&item.id).as_deref(),
            Some("auth=tok123")
        );

        let segs = vec![
            SegmentRecord {
                download_id: item.id.clone(),
                idx: 0,
                start: 0,
                end: 499,
                downloaded: 250,
            },
            SegmentRecord {
                download_id: item.id.clone(),
                idx: 1,
                start: 500,
                end: 999,
                downloaded: 250,
            },
        ];
        db.save_segments(&item.id, &segs).unwrap();

        let loaded = db.list_downloads().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].segments.len(), 2);
        assert_eq!(loaded[0].downloaded, 500);
        assert_eq!(db.search_downloads("linux").unwrap().len(), 1);
    }

    #[test]
    fn test_inplace_v1_to_v2_migration_preserves_rows() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("fluxa.db");

        // 1. Manually create a v1 database with user_version = 1
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                PRAGMA user_version = 1;

                CREATE TABLE downloads (
                    id TEXT PRIMARY KEY,
                    url TEXT NOT NULL,
                    final_url TEXT,
                    mirrors_json TEXT NOT NULL DEFAULT '[]',
                    file_name TEXT NOT NULL,
                    dir TEXT NOT NULL,
                    size INTEGER,
                    downloaded INTEGER NOT NULL DEFAULT 0,
                    status TEXT NOT NULL,
                    kind TEXT NOT NULL DEFAULT 'https',
                    mode TEXT NOT NULL DEFAULT 'segmented',
                    category_id TEXT NOT NULL,
                    queue_id TEXT,
                    max_connections INTEGER NOT NULL DEFAULT 8,
                    speed_limit_bps INTEGER,
                    created_at INTEGER NOT NULL,
                    completed_at INTEGER,
                    referer TEXT,
                    user_agent TEXT,
                    headers_json TEXT NOT NULL DEFAULT '{}',
                    cookies_ref TEXT,
                    etag TEXT,
                    last_modified TEXT,
                    checksum_algo TEXT,
                    checksum TEXT,
                    computed_checksum TEXT,
                    error TEXT,
                    post_action_json TEXT NOT NULL DEFAULT '{"type":"none"}',
                    tags_json TEXT NOT NULL DEFAULT '[]',
                    rating INTEGER NOT NULL DEFAULT 0,
                    notes TEXT NOT NULL DEFAULT '',
                    page_url TEXT
                );

                CREATE TABLE categories (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    extensions TEXT NOT NULL,
                    default_dir TEXT NOT NULL,
                    color TEXT NOT NULL,
                    domain_rules TEXT NOT NULL DEFAULT '[]'
                );

                CREATE TABLE queues (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    max_parallel INTEGER NOT NULL DEFAULT 4,
                    schedule_id TEXT,
                    speed_limit INTEGER
                );

                CREATE TABLE settings (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );

                INSERT INTO downloads (
                    id, url, file_name, dir, size, downloaded, status, kind, mode,
                    category_id, created_at
                ) VALUES (
                    'v1-download-123', 'https://example.com/v1.iso', 'v1.iso', 'C:\\Downloads',
                    1048576, 524288, 'downloading', 'https', 'segmented', 'general', 1700000000
                );
                "#,
            ).unwrap();
        }

        // 2. Open via StorageDb::open
        let db = StorageDb::open(&db_path).expect("v1 DB must open and upgrade in-place");

        // 3. Verify user_version was bumped to CURRENT_DB_VERSION (3)
        let uv: u32 = db.conn.lock().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(uv, CURRENT_DB_VERSION, "user_version must be bumped to CURRENT_DB_VERSION");

        // 4. Verify no .legacy- backup was created
        let backup_exists = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains("legacy"));
        assert!(!backup_exists, "No legacy backup should be created for v1 db");

        // 5. Verify existing row is preserved and has None for new media columns
        let list = db.list_downloads().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "v1-download-123");
        assert_eq!(list[0].file_name, "v1.iso");
        assert_eq!(list[0].media_type, None);
        assert_eq!(list[0].media_format_id, None);

        // 6. Verify we can update and query media_type and media_format_id
        let mut item = list[0].clone();
        item.media_type = Some("ytdlp".into());
        item.media_format_id = Some("137".into());
        db.upsert_download(&item, None).unwrap();

        let updated = db.list_downloads().unwrap();
        assert_eq!(updated[0].media_type.as_deref(), Some("ytdlp"));
        assert_eq!(updated[0].media_format_id.as_deref(), Some("137"));
    }
}
