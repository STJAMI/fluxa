pub mod brand;
pub mod error;
pub mod models;
pub mod pe_audit;
pub mod protocol;

pub use brand::*;
pub use error::*;
pub use models::*;
pub use protocol::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_constants_are_consistent() {
        let info = BrandInfo::default();
        assert_eq!(info.app_name, "Fluxa");
        assert_eq!(info.url_scheme, "fluxa");
        assert_eq!(info.part_extension, ".fluxa-part");
        let ts = generate_ts_brand_source();
        assert!(ts.contains("APP_NAME: \"Fluxa\""));
        assert!(ts.contains("EXTENSION_ID: \"fluxa-extension@fluxa.app\""));
    }

    #[test]
    fn segment_record_math_is_exact() {
        let seg = SegmentRecord {
            download_id: "d1".into(),
            idx: 0,
            start: 0,
            end: 999,
            downloaded: 400,
        };
        assert_eq!(seg.total_len(), 1000);
        assert_eq!(seg.remaining(), 600);
        assert_eq!(seg.next_offset(), 400);
        assert!(!seg.is_complete());
    }

    #[test]
    fn monotonic_revision_ordering_in_progress_diff_and_download_upserted() {
        use std::collections::BTreeMap;

        let item = DownloadItem {
            id: "dl-rev-test".to_string(),
            url: "https://example.com/test".to_string(),
            final_url: None,
            mirrors: vec![],
            file_name: "test.bin".to_string(),
            dir: "/tmp".to_string(),
            size: Some(1000),
            downloaded: 0,
            status: DownloadStatus::Queued,
            kind: DownloadKind::Https,
            mode: StreamMode::Single,
            category_id: "other".to_string(),
            queue_id: None,
            max_connections: 1,
            speed_limit_bps: None,
            speed_bps: 0,
            eta_secs: None,
            created_at: 0,
            completed_at: None,
            referer: None,
            user_agent: None,
            headers: BTreeMap::new(),
            etag: None,
            last_modified: None,
            checksum_algo: None,
            expected_checksum: None,
            computed_checksum: None,
            error: None,
            segments: vec![],
            post_action: Default::default(),
            tags: vec![],
            rating: 0,
            notes: String::new(),
            page_url: None,
            revision: 1,
            media_type: None,
            media_format_id: None,
            upload_speed_bps: None,
            peers: None,
        };

        let diff_old = ProgressDiff {
            id: "dl-rev-test".to_string(),
            revision: 1,
            downloaded: 100,
            size: Some(1000),
            speed_bps: 50,
            eta_secs: Some(18),
            status: DownloadStatus::Downloading,
            error: None,
            segments: vec![],
            upload_speed_bps: None,
            peers: None,
        };

        let diff_new = ProgressDiff {
            id: "dl-rev-test".to_string(),
            revision: 2,
            downloaded: 200,
            size: Some(1000),
            speed_bps: 100,
            eta_secs: Some(8),
            status: DownloadStatus::Downloading,
            error: None,
            segments: vec![],
            upload_speed_bps: None,
            peers: None,
        };

        // Monotonic ordering verification
        assert!(diff_new.revision > diff_old.revision);
        assert!(diff_new.revision > item.revision);

        // DownloadUpserted CoreEvent wire serialization preserves revision
        let ev = CoreEvent::DownloadUpserted(Box::new(item));
        let ev_json = serde_json::to_string(&ev).unwrap();
        assert!(ev_json.contains("\"revision\":1"));

        // ProgressDiff wire serialization preserves revision
        let diff_json = serde_json::to_string(&diff_new).unwrap();
        assert!(diff_json.contains("\"revision\":2"));

        // Default backward-compatibility deserialization (omitted revision defaults to 0)
        let legacy_json = r#"{"id":"legacy","downloaded":0,"speed_bps":0,"status":"queued","segments":[]}"#;
        let parsed_diff: ProgressDiff = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed_diff.revision, 0);
    }

    #[test]
    fn certificate_error_classification_and_transient_tls_distinction() {
        // "tls handshake eof" must be treated as transient network error, NOT a certificate error
        let transient_err = FluxaError::Network("client error (Connect): tls handshake eof".into());
        assert!(!transient_err.is_certificate_error(), "tls handshake eof must not be classified as certificate error");
        assert!(!transient_err.is_non_retryable(), "tls handshake eof must be retryable");
        assert!(transient_err.is_transient_network_error(), "tls handshake eof must be transient");

        // "InvalidCertificate(UnknownIssuer)" must be classified as a certificate error and NOT transient
        let cert_err = FluxaError::Network("client error (Connect): InvalidCertificate(UnknownIssuer)".into());
        assert!(cert_err.is_certificate_error(), "InvalidCertificate(UnknownIssuer) must be a certificate error");
        assert!(cert_err.is_non_retryable(), "InvalidCertificate(UnknownIssuer) must be non-retryable");
        assert!(!cert_err.is_transient_network_error(), "InvalidCertificate(UnknownIssuer) must not be transient");
    }
}
