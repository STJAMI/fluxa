//! Positional file I/O, write coalescing buffer, Windows filename sanitization,
//! disk space verification, conflict resolution, and Mark-of-the-Web (MOTW).
//! Blueprint §4.2, §4.3, §4.4.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fluxa_common::{brand::PART_EXTENSION, ConflictPolicy, FluxaError, FluxaResult};

/// Default per-segment write buffer size (2 MiB, within the 1–4 MB Blueprint §4.2 range).
pub const SEGMENT_WRITE_BUFFER_SIZE: usize = 2 * 1024 * 1024;

/// Sanitizes a filename for Windows 11, stripping illegal characters, control bytes,
/// trailing dots/spaces, and reserved DOS device names.
pub fn sanitize_windows_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            other => other,
        })
        .collect();

    let trimmed = cleaned.trim().trim_end_matches(['.', ' ']);
    let candidate = if trimmed.is_empty() {
        "download.bin".to_string()
    } else {
        trimmed.to_string()
    };

    let stem = candidate
        .split('.')
        .next()
        .unwrap_or(&candidate)
        .trim_end()
        .to_ascii_uppercase();
    let is_reserved = matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );

    let mut result = if is_reserved {
        format!("_{candidate}")
    } else {
        candidate
    };

    // Cap filename length to 220 UTF-16 code units so `.fluxa-part` fits Windows 255-unit component limit.
    let utf16_len = |s: &str| s.encode_utf16().count();
    let truncate_utf16 = |s: &str, max_units: usize| -> String {
        let mut out = String::new();
        let mut units = 0usize;
        for ch in s.chars() {
            let u = ch.len_utf16();
            if units + u > max_units {
                break;
            }
            out.push(ch);
            units += u;
        }
        out
    };

    if utf16_len(&result) > 220 {
        if let Some((base, ext)) = result.rsplit_once('.') {
            let ext_units = utf16_len(ext);
            if !base.is_empty() && ext_units > 0 && ext_units <= 32 {
                let max_base = 219usize.saturating_sub(ext_units);
                let truncated = truncate_utf16(base, max_base);
                let truncated = truncated.trim_end_matches(['.', ' ']);
                result = if truncated.is_empty() {
                    format!("file.{ext}")
                } else {
                    format!("{truncated}.{ext}")
                };
            } else {
                result = truncate_utf16(&result, 220);
            }
        } else {
            result = truncate_utf16(&result, 220);
        }
        let cleaned_tail = result.trim_end_matches(['.', ' ']).to_string();
        result = if cleaned_tail.is_empty() {
            "download.bin".to_string()
        } else {
            cleaned_tail
        };
    }

    result
}

/// Resolves target output path according to the user's `ConflictPolicy`.
pub fn resolve_output_path(
    dir: &Path,
    file_name: &str,
    policy: ConflictPolicy,
) -> FluxaResult<PathBuf> {
    let sanitized = sanitize_windows_filename(file_name);
    let candidate = dir.join(&sanitized);

    if !candidate.exists() {
        return Ok(candidate);
    }

    match policy {
        ConflictPolicy::Overwrite => Ok(candidate),
        ConflictPolicy::Ask | ConflictPolicy::Skip => Err(FluxaError::FileConflict {
            path: candidate.to_string_lossy().into_owned(),
        }),
        ConflictPolicy::Rename => {
            let (stem, ext) = match sanitized.rsplit_once('.') {
                Some((s, e)) if !s.is_empty() => (s.to_string(), Some(e.to_string())),
                _ => (sanitized.clone(), None),
            };
            for idx in 1..10_000u32 {
                let numbered = match &ext {
                    Some(e) => format!("{stem} ({idx}).{e}"),
                    None => format!("{stem} ({idx})"),
                };
                let path = dir.join(numbered);
                if !path.exists() {
                    return Ok(path);
                }
            }
            Err(FluxaError::FileConflict {
                path: candidate.to_string_lossy().into_owned(),
            })
        }
    }
}

/// Computes the `.fluxa-part` temporary path for a final destination path.
pub fn part_file_path(final_path: &Path) -> PathBuf {
    let mut os = final_path.as_os_str().to_os_string();
    os.push(PART_EXTENSION);
    PathBuf::from(os)
}

/// Queries available free bytes on the disk hosting `dir`.
pub fn available_disk_space(dir: &Path) -> FluxaResult<u64> {
    std::fs::create_dir_all(dir)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

        let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
        wide.push(0);
        let mut free_available: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_available as *mut u64,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(FluxaError::Io("GetDiskFreeSpaceExW failed".into()));
        }
        Ok(free_available)
    }
    #[cfg(not(windows))]
    {
        Ok(u64::MAX)
    }
}

/// Verifies sufficient disk space before starting or preallocating a download.
pub fn ensure_disk_space(dir: &Path, required_bytes: u64) -> FluxaResult<()> {
    let available = available_disk_space(dir)?;
    if available < required_bytes {
        return Err(FluxaError::InsufficientDiskSpace {
            required: required_bytes,
            available,
        });
    }
    Ok(())
}

/// Thread-safe positional file writer backed by Windows `seek_write` so concurrent
/// segment workers never contend on a shared file cursor.
#[derive(Clone)]
pub struct PositionalFileWriter {
    file: Arc<File>,
    part_path: PathBuf,
}

impl PositionalFileWriter {
    pub fn open_or_create(part_path: &Path, preallocate_size: Option<u64>) -> FluxaResult<Self> {
        let existing_len = std::fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);
        if let Some(parent) = part_path.parent() {
            std::fs::create_dir_all(parent)?;
            if let Some(size) = preallocate_size {
                let needed = size.saturating_sub(existing_len);
                if needed > 0 {
                    ensure_disk_space(parent, needed)?;
                }
            }
        }

        let mut opts = OpenOptions::new();
        opts.create(true).truncate(false).read(true).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 0x0000_0001;
            const FILE_SHARE_WRITE: u32 = 0x0000_0002;
            const FILE_SHARE_DELETE: u32 = 0x0000_0004;
            opts.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
        }
        let file = opts.open(part_path)?;

        if let Some(size) = preallocate_size {
            let current_len = file.metadata()?.len();
            if current_len != size {
                file.set_len(size)?;
            }
        }

        Ok(Self {
            file: Arc::new(file),
            part_path: part_path.to_path_buf(),
        })
    }

    pub fn set_len(&self, size: u64) -> FluxaResult<()> {
        self.file.set_len(size)?;
        Ok(())
    }

    pub fn write_all_at(&self, mut offset: u64, mut buf: &[u8]) -> FluxaResult<()> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileExt;
            while !buf.is_empty() {
                let written = self.file.seek_write(buf, offset)?;
                if written == 0 {
                    return Err(FluxaError::Io("seek_write wrote 0 bytes".into()));
                }
                offset += written as u64;
                buf = &buf[written..];
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let mut f = self.file.try_clone()?;
            f.seek(SeekFrom::Start(offset))?;
            f.write_all(buf)?;
            Ok(())
        }
    }

    pub fn sync_all(&self) -> FluxaResult<()> {
        self.file.sync_all()?;
        Ok(())
    }

    pub fn finalize_to(self, final_path: &Path) -> FluxaResult<()> {
        self.file.sync_all()?;
        drop(self.file);
        move_file_cross_device(&self.part_path, final_path)?;
        Ok(())
    }
}

fn copy_file_via_temp_and_replace(src: &Path, dst: &Path, rename_err: &std::io::Error) -> FluxaResult<()> {
    let tmp_dst = PathBuf::from(format!("{}.fluxa-copy-tmp", dst.display()));
    let _ = std::fs::remove_file(&tmp_dst);
    if let Err(copy_err) = std::fs::copy(src, &tmp_dst) {
        let _ = std::fs::remove_file(&tmp_dst);
        return Err(FluxaError::Io(format!(
            "Failed to move file across devices from {} to {}: rename ({rename_err}), copy ({copy_err})",
            src.display(),
            dst.display()
        )));
    }
    if let Ok(f) = File::open(&tmp_dst) {
        let _ = f.sync_all();
    }
    if let Err(final_rename_err) = std::fs::rename(&tmp_dst, dst) {
        let _ = std::fs::remove_file(&tmp_dst);
        return Err(FluxaError::Io(format!(
            "Failed to finalize cross-device copy to {}: {final_rename_err}",
            dst.display()
        )));
    }
    let _ = std::fs::remove_file(src);
    Ok(())
}

/// Moves a file from `src` to `dst`, seamlessly falling back to temp-copy + `sync_all()` +
/// atomic `std::fs::rename` + `remove_file(src)` when crossing volume/device boundaries.
pub fn move_file_cross_device(src: &Path, dst: &Path) -> FluxaResult<()> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(rename_err) => copy_file_via_temp_and_replace(src, dst, &rename_err),
    }
}

/// Coalesces network chunks into a 1–4 MB per-segment buffer before flushing to disk.
pub struct SegmentWriteBuffer {
    writer: PositionalFileWriter,
    base_offset: u64,
    buf: Vec<u8>,
    capacity: usize,
}

impl SegmentWriteBuffer {
    pub fn new(writer: PositionalFileWriter, start_offset: u64, capacity: usize) -> Self {
        let cap = capacity.clamp(64 * 1024, 4 * 1024 * 1024);
        Self {
            writer,
            base_offset: start_offset,
            buf: Vec::with_capacity(cap),
            capacity: cap,
        }
    }

    pub fn push(&mut self, mut data: &[u8]) -> FluxaResult<usize> {
        let total_len = data.len();
        while !data.is_empty() {
            let space = self.capacity - self.buf.len();
            if data.len() >= space {
                self.buf.extend_from_slice(&data[..space]);
                self.flush()?;
                data = &data[space..];
            } else {
                self.buf.extend_from_slice(data);
                break;
            }
        }
        Ok(total_len)
    }

    pub fn flush(&mut self) -> FluxaResult<()> {
        if !self.buf.is_empty() {
            self.writer.write_all_at(self.base_offset, &self.buf)?;
            self.base_offset += self.buf.len() as u64;
            self.buf.clear();
        }
        Ok(())
    }

    /// Returns the exact byte offset in the file up to which buffered data has been physically flushed.
    pub fn flushed_offset(&self) -> u64 {
        self.base_offset
    }
}

/// Writes the Windows Mark-of-the-Web (`:Zone.Identifier` NTFS Alternate Data Stream)
/// so Windows SmartScreen treats downloaded files properly (Blueprint §4.4).
pub fn write_mark_of_the_web(
    file_path: &Path,
    host_url: &str,
    referrer_url: Option<&str>,
) -> FluxaResult<()> {
    let mut ads_os = file_path.as_os_str().to_os_string();
    ads_os.push(":Zone.Identifier");
    let ads_path = PathBuf::from(ads_os);

    let mut content = String::from("[ZoneTransfer]\r\nZoneId=3\r\n");
    if let Some(ref_url) = referrer_url {
        if !ref_url.is_empty() {
            content.push_str(&format!("ReferrerUrl={}\r\n", sanitize_zone_url(ref_url)));
        }
    }
    content.push_str(&format!("HostUrl={}\r\n", sanitize_zone_url(host_url)));

    let mut f = File::create(ads_path)?;
    f.write_all(content.as_bytes())?;
    f.flush()?;
    Ok(())
}

fn sanitize_zone_url(url_str: &str) -> String {
    if let Ok(mut parsed) = url::Url::parse(url_str) {
        let _ = parsed.set_username("");
        let _ = parsed.set_password(None);
        parsed.to_string()
    } else {
        url_str.replace(['\r', '\n'], "")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizer_blocks_reserved_and_illegal_characters() {
        assert_eq!(sanitize_windows_filename("CON.txt"), "_CON.txt");
        assert_eq!(
            sanitize_windows_filename("my:file*name?.mp4 . "),
            "my_file_name_.mp4"
        );
        assert_eq!(sanitize_windows_filename("   "), "download.bin");
    }

    #[test]
    fn positional_writer_and_motw_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let final_path = dir.path().join("sample.bin");
        let part_path = part_file_path(&final_path);

        let writer = PositionalFileWriter::open_or_create(&part_path, Some(10)).unwrap();
        writer.write_all_at(5, b"WORLD").unwrap();
        writer.write_all_at(0, b"HELLO").unwrap();
        writer.finalize_to(&final_path).unwrap();

        let bytes = std::fs::read(&final_path).unwrap();
        assert_eq!(&bytes, b"HELLOWORLD");

        write_mark_of_the_web(
            &final_path,
            "https://user:pass@example.com/sample.bin",
            Some("https://example.com/index.html"),
        )
        .unwrap();

        let mut ads_os = final_path.as_os_str().to_os_string();
        ads_os.push(":Zone.Identifier");
        let ads_text = std::fs::read_to_string(PathBuf::from(ads_os)).unwrap();
        assert!(ads_text.contains("ZoneId=3"));
        assert!(!ads_text.contains("pass"));
    }

    #[test]
    fn cross_device_temp_copy_atomically_replaces_dst_and_cleans_up_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source.bin");
        let dst = dir.path().join("nested").join("dest.bin");
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::write(&src, b"atomic-cross-volume-payload").unwrap();
        std::fs::write(&dst, b"old-content").unwrap();

        let sim_exdev = std::io::Error::from_raw_os_error(17);
        copy_file_via_temp_and_replace(&src, &dst, &sim_exdev).unwrap();

        assert!(!src.exists(), "source must be removed after temp copy + rename");
        assert_eq!(std::fs::read(&dst).unwrap(), b"atomic-cross-volume-payload");
        let tmp_dst = PathBuf::from(format!("{}.fluxa-copy-tmp", dst.display()));
        assert!(!tmp_dst.exists(), "temporary sibling file must not remain");

        // Failure case (missing source): existing dst must remain intact and no .fluxa-copy-tmp left behind
        let missing_src = dir.path().join("does_not_exist.bin");
        assert!(copy_file_via_temp_and_replace(&missing_src, &dst, &sim_exdev).is_err());
        assert_eq!(
            std::fs::read(&dst).unwrap(),
            b"atomic-cross-volume-payload",
            "failed copy must not clobber existing destination file"
        );
        assert!(!tmp_dst.exists(), "failed copy must clean up .fluxa-copy-tmp");
    }
}
