//! Metalink v4 (`.meta4`) and v3 (`.metalink`) parser for mirror & checksum import.
//! Blueprint §4.4 & §4.6: "Mirror support: multiple URLs for one file; Metalink import."

use fluxa_common::{ChecksumAlgo, FluxaError, FluxaResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetalinkFileSpec {
    pub file_name: String,
    pub size: Option<u64>,
    pub checksum: Option<(ChecksumAlgo, String)>,
    pub urls: Vec<String>,
}

/// Parses an XML `.meta4` or `.metalink` document into one or more `MetalinkFileSpec` items.
pub fn parse_metalink_xml(xml_text: &str) -> FluxaResult<Vec<MetalinkFileSpec>> {
    let doc = roxmltree::Document::parse(xml_text)
        .map_err(|e| FluxaError::Protocol(format!("Invalid Metalink XML: {e}")))?;

    let mut out = Vec::new();
    for file_node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("file"))
    {
        let Some(name) = file_node.attribute("name").map(|s| s.trim().to_string()) else {
            continue;
        };
        if name.is_empty() || name.contains("..") || name.contains('/') || name.contains('\\') {
            return Err(FluxaError::SecurityViolation(format!(
                "Unsafe Metalink filename: {name}"
            )));
        }

        let mut size: Option<u64> = None;
        let mut checksum: Option<(ChecksumAlgo, String)> = None;
        let mut prioritized_urls: Vec<(u32, String)> = Vec::new();

        for child in file_node.children().filter(|c| c.is_element()) {
            let tag = child.tag_name().name();
            if tag.eq_ignore_ascii_case("size") {
                size = child.text().and_then(|t| t.trim().parse::<u64>().ok());
            } else if tag.eq_ignore_ascii_case("hash") {
                if let (Some(t), Some(val)) = (child.attribute("type"), child.text()) {
                    if let Some(algo) = ChecksumAlgo::from_db(t) {
                        checksum = Some((algo, val.trim().to_ascii_lowercase()));
                    }
                }
            } else if tag.eq_ignore_ascii_case("url") {
                if let Some(u) = child.text().map(|t| t.trim().to_string()) {
                    if u.starts_with("http://")
                        || u.starts_with("https://")
                        || u.starts_with("ftp://")
                    {
                        let prio = child
                            .attribute("priority")
                            .and_then(|p| p.parse::<u32>().ok())
                            .unwrap_or(100);
                        prioritized_urls.push((prio, u));
                    }
                }
            } else if tag.eq_ignore_ascii_case("resources") {
                for res_url in child
                    .children()
                    .filter(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case("url"))
                {
                    if let Some(u) = res_url.text().map(|t| t.trim().to_string()) {
                        if u.starts_with("http://")
                            || u.starts_with("https://")
                            || u.starts_with("ftp://")
                        {
                            let prio = res_url
                                .attribute("preference")
                                .and_then(|p| p.parse::<u32>().ok())
                                .map(|pref| 1000u32.saturating_sub(pref))
                                .unwrap_or(100);
                            prioritized_urls.push((prio, u));
                        }
                    }
                }
            }
        }

        prioritized_urls.sort_by_key(|(prio, _)| *prio);
        let urls: Vec<String> = prioritized_urls.into_iter().map(|(_, u)| u).collect();
        if !urls.is_empty() {
            out.push(MetalinkFileSpec {
                file_name: name,
                size,
                checksum,
                urls,
            });
        }
    }

    if out.is_empty() {
        return Err(FluxaError::Protocol(
            "Metalink contains no valid <file> entries".into(),
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_meta4_priorities_and_sha256() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <metalink xmlns="urn:ietf:params:xml:ns:metalink">
          <file name="ubuntu.iso">
            <size>1048576</size>
            <hash type="sha-256">ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad</hash>
            <url priority="2">https://mirror2.example.com/ubuntu.iso</url>
            <url priority="1">https://mirror1.example.com/ubuntu.iso</url>
          </file>
        </metalink>"#;
        let specs = parse_metalink_xml(xml).unwrap();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].file_name, "ubuntu.iso");
        assert_eq!(specs[0].size, Some(1048576));
        assert_eq!(specs[0].urls[0], "https://mirror1.example.com/ubuntu.iso");
    }
}
