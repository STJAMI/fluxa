pub mod brand;
pub mod error;
pub mod models;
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
        assert!(ts.contains("EXTENSION_ID: \"fluxa@fluxa.app\""));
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
}
