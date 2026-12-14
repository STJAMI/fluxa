//! Single source of truth for application branding and system identifiers.
//! Blueprint §1 & §16: "Keep the app name in one constants file."

use serde::{Deserialize, Serialize};

pub const APP_NAME: &str = "Fluxa";
pub const APP_DISPLAY_NAME: &str = "Fluxa Download Manager";
pub const APP_SLUG: &str = "fluxa";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const URL_SCHEME: &str = "fluxa";
pub const PART_EXTENSION: &str = ".fluxa-part";
pub const BACKUP_EXTENSION: &str = ".fluxabak";
pub const PORTABLE_FLAG_FILE: &str = "portable.flag";
pub const NATIVE_HOST_NAME: &str = "com.fluxa.host";
pub const CHROMIUM_NATIVE_HOST_MANIFEST_FILENAME: &str = "com.fluxa.host.chromium.json";
pub const EXTENSION_ID: &str = "fluxa-extension@fluxa.app";
pub const CHROMIUM_EXTENSION_ID: &str = "elfekgpegmoilplfnlbhonoieollpbcc";
pub const LEGACY_EXTENSION_ID: &str = "fluxa@fluxa.app";
pub const NAMED_PIPE_PATH: &str = r"\\.\pipe\fluxa-core-ipc";
pub const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/STJAMI/fluxa/releases/latest";
pub const DEFAULT_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:132.0) Gecko/20100101 Firefox/132.0";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BrandInfo {
    pub app_name: &'static str,
    pub app_display_name: &'static str,
    pub app_slug: &'static str,
    pub app_version: &'static str,
    pub url_scheme: &'static str,
    pub part_extension: &'static str,
    pub backup_extension: &'static str,
    pub native_host_name: &'static str,
    pub extension_id: &'static str,
    pub chromium_extension_id: &'static str,
}

impl Default for BrandInfo {
    fn default() -> Self {
        Self {
            app_name: APP_NAME,
            app_display_name: APP_DISPLAY_NAME,
            app_slug: APP_SLUG,
            app_version: APP_VERSION,
            url_scheme: URL_SCHEME,
            part_extension: PART_EXTENSION,
            backup_extension: BACKUP_EXTENSION,
            native_host_name: NATIVE_HOST_NAME,
            extension_id: EXTENSION_ID,
            chromium_extension_id: CHROMIUM_EXTENSION_ID,
        }
    }
}

/// Generates the TypeScript constants file (`ui/src/lib/brand.gen.ts`) so the UI
/// and browser extension never hard-code the application name.
pub fn generate_ts_brand_source() -> String {
    format!(
        r#"// AUTO-GENERATED from crates/fluxa-common/src/brand.rs — DO NOT EDIT MANUALLY
export const BRAND = {{
  APP_NAME: "{APP_NAME}",
  APP_DISPLAY_NAME: "{APP_DISPLAY_NAME}",
  APP_SLUG: "{APP_SLUG}",
  APP_VERSION: "{APP_VERSION}",
  URL_SCHEME: "{URL_SCHEME}",
  PART_EXTENSION: "{PART_EXTENSION}",
  BACKUP_EXTENSION: "{BACKUP_EXTENSION}",
  NATIVE_HOST_NAME: "{NATIVE_HOST_NAME}",
  EXTENSION_ID: "{EXTENSION_ID}",
  CHROMIUM_EXTENSION_ID: "{CHROMIUM_EXTENSION_ID}",
}} as const;
"#
    )
}
