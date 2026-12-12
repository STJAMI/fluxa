//! Pure-Rust PE32 (x86) & PE32+ (x64) header and Import Directory auditor.
//!
//! Used by automated regression tests and release verification to guarantee that
//! `fluxa.exe` and `fluxa-host.exe` remain strictly compatible with Windows 7 SP1
//! (NT 6.1) on both `x86_64` (`0x8664`) and `i686` (`0x014c`) architectures, with
//! zero Windows 8+/10+ DLL/symbol imports and zero dynamic CRT (`VCRUNTIME140` /
//! `api-ms-win-crt-*`) dependencies.

use std::collections::BTreeMap;
use std::path::Path;

pub const IMAGE_FILE_MACHINE_I386: u16 = 0x014c;
pub const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeAuditInfo {
    pub machine: u16,
    pub is_pe32_plus: bool,
    pub major_os_version: u16,
    pub minor_os_version: u16,
    pub major_subsystem_version: u16,
    pub minor_subsystem_version: u16,
    pub subsystem: u16,
    /// Lowercase DLL name -> imported function names (ordinals formatted as `#<ord>`).
    pub imports: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Copy)]
struct SectionHeader {
    virtual_size: u32,
    virtual_address: u32,
    size_of_raw_data: u32,
    pointer_to_raw_data: u32,
}

fn read_u16_le(bytes: &[u8], off: usize) -> Result<u16, String> {
    let slice = bytes
        .get(off..off + 2)
        .ok_or_else(|| format!("PE truncated reading u16 at 0x{off:x}"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Result<u32, String> {
    let slice = bytes
        .get(off..off + 4)
        .ok_or_else(|| format!("PE truncated reading u32 at 0x{off:x}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(bytes: &[u8], off: usize) -> Result<u64, String> {
    let slice = bytes
        .get(off..off + 8)
        .ok_or_else(|| format!("PE truncated reading u64 at 0x{off:x}"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn rva_to_offset(sections: &[SectionHeader], rva: u32) -> Option<usize> {
    for sec in sections {
        let span = sec.virtual_size.max(sec.size_of_raw_data);
        if rva >= sec.virtual_address && rva < sec.virtual_address.saturating_add(span) {
            let delta = rva - sec.virtual_address;
            if delta < sec.size_of_raw_data {
                return Some(sec.pointer_to_raw_data.saturating_add(delta) as usize);
            }
        }
    }
    None
}

fn read_c_string(bytes: &[u8], off: usize) -> Result<String, String> {
    let tail = bytes
        .get(off..)
        .ok_or_else(|| format!("PE string offset 0x{off:x} out of bounds"))?;
    let end = tail
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| format!("Unterminated PE string at 0x{off:x}"))?;
    Ok(String::from_utf8_lossy(&tail[..end]).into_owned())
}

/// Parses a Windows PE32 / PE32+ executable from raw bytes.
pub fn parse_pe_bytes(bytes: &[u8]) -> Result<PeAuditInfo, String> {
    if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
        return Err("Not a valid MZ/PE executable".into());
    }
    let pe_off = read_u32_le(bytes, 0x3C)? as usize;
    if bytes.get(pe_off..pe_off + 4) != Some(b"PE\0\0") {
        return Err("Missing PE\\0\\0 signature".into());
    }

    let coff_off = pe_off + 4;
    let machine = read_u16_le(bytes, coff_off)?;
    let num_sections = read_u16_le(bytes, coff_off + 2)? as usize;
    let opt_size = read_u16_le(bytes, coff_off + 16)? as usize;

    let opt_off = coff_off + 20;
    let magic = read_u16_le(bytes, opt_off)?;
    let is_pe32_plus = match magic {
        0x010B => false,
        0x020B => true,
        other => return Err(format!("Unsupported PE optional header magic 0x{other:04x}")),
    };

    let major_os_version = read_u16_le(bytes, opt_off + 40)?;
    let minor_os_version = read_u16_le(bytes, opt_off + 42)?;
    let major_subsystem_version = read_u16_le(bytes, opt_off + 48)?;
    let minor_subsystem_version = read_u16_le(bytes, opt_off + 50)?;
    let subsystem = read_u16_le(bytes, opt_off + 68)?;

    let data_dir_off = opt_off + if is_pe32_plus { 112 } else { 96 };
    let num_rva_and_sizes = read_u32_le(bytes, opt_off + if is_pe32_plus { 108 } else { 92 })?;

    let sections_off = opt_off + opt_size;
    let mut sections = Vec::with_capacity(num_sections);
    for i in 0..num_sections {
        let s = sections_off + i * 40;
        sections.push(SectionHeader {
            virtual_size: read_u32_le(bytes, s + 8)?,
            virtual_address: read_u32_le(bytes, s + 12)?,
            size_of_raw_data: read_u32_le(bytes, s + 16)?,
            pointer_to_raw_data: read_u32_le(bytes, s + 20)?,
        });
    }

    let mut imports: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if num_rva_and_sizes > 1 {
        let import_dir_rva = read_u32_le(bytes, data_dir_off + 8)?;
        let import_dir_size = read_u32_le(bytes, data_dir_off + 12)?;
        if import_dir_rva != 0 && import_dir_size != 0 {
            let mut desc_off = rva_to_offset(&sections, import_dir_rva)
                .ok_or_else(|| format!("Import directory RVA 0x{import_dir_rva:x} unmapped"))?;
            loop {
                let orig_first_thunk = read_u32_le(bytes, desc_off)?;
                let name_rva = read_u32_le(bytes, desc_off + 12)?;
                let first_thunk = read_u32_le(bytes, desc_off + 16)?;
                if orig_first_thunk == 0 && name_rva == 0 && first_thunk == 0 {
                    break;
                }
                let dll_off = rva_to_offset(&sections, name_rva)
                    .ok_or_else(|| format!("Import DLL name RVA 0x{name_rva:x} unmapped"))?;
                let dll_name = read_c_string(bytes, dll_off)?.to_ascii_lowercase();

                let thunk_rva = if orig_first_thunk != 0 {
                    orig_first_thunk
                } else {
                    first_thunk
                };
                let mut funcs = Vec::new();
                if let Some(mut thunk_off) = rva_to_offset(&sections, thunk_rva) {
                    loop {
                        if is_pe32_plus {
                            let val = read_u64_le(bytes, thunk_off)?;
                            if val == 0 {
                                break;
                            }
                            if (val & (1u64 << 63)) != 0 {
                                funcs.push(format!("#{}", val & 0xFFFF));
                            } else if let Some(hint_off) = rva_to_offset(&sections, val as u32) {
                                funcs.push(read_c_string(bytes, hint_off + 2)?);
                            }
                            thunk_off += 8;
                        } else {
                            let val = read_u32_le(bytes, thunk_off)?;
                            if val == 0 {
                                break;
                            }
                            if (val & (1u32 << 31)) != 0 {
                                funcs.push(format!("#{}", val & 0xFFFF));
                            } else if let Some(hint_off) = rva_to_offset(&sections, val) {
                                funcs.push(read_c_string(bytes, hint_off + 2)?);
                            }
                            thunk_off += 4;
                        }
                    }
                }
                imports.entry(dll_name).or_default().extend(funcs);
                desc_off += 20;
            }
        }
    }

    Ok(PeAuditInfo {
        machine,
        is_pe32_plus,
        major_os_version,
        minor_os_version,
        major_subsystem_version,
        minor_subsystem_version,
        subsystem,
        imports,
    })
}

pub fn parse_pe_file(path: &Path) -> Result<PeAuditInfo, String> {
    let bytes = std::fs::read(path)
        .map_err(|e| format!("Failed to read PE file '{}': {e}", path.display()))?;
    parse_pe_bytes(&bytes)
}

/// List of Windows 8+ / Windows 10+ APIs that must never be statically imported by a
/// Windows 7 SP1 compatible Fluxa binary.
pub const FORBIDDEN_WIN8_PLUS_IMPORTS: &[&str] = &[
    "WaitOnAddress",
    "WakeByAddressSingle",
    "WakeByAddressAll",
    "ProcessPrng",
    "GetSystemTimePreciseAsFileTime",
    "EventSetInformation",
    "RoOriginateErrorW",
    "RoOriginateError",
    "RoInitialize",
    "GetDpiForWindow",
    "SetProcessDpiAwarenessContext",
    "CreateFile2",
    "GetTempPath2W",
    "GetTempPath2A",
    "VirtualAlloc2",
    "DiscardVirtualMemory",
    "PrefetchVirtualMemory",
    "GetPackagesByPackageFamily",
    "CoCreateFreeThreadedMarshaler",
];

/// Audits a parsed PE binary for Windows 7 SP1 compatibility and returns any violations.
pub fn audit_win7_compatibility(
    info: &PeAuditInfo,
    expected_machine: Option<u16>,
    expected_subsystem: Option<u16>,
) -> Vec<String> {
    let mut violations = Vec::new();

    if let Some(m) = expected_machine {
        if info.machine != m {
            violations.push(format!(
                "Machine mismatch: expected 0x{m:04x}, found 0x{:04x}",
                info.machine
            ));
        }
    }
    if let Some(sub) = expected_subsystem {
        if info.subsystem != sub {
            violations.push(format!(
                "Subsystem mismatch: expected {sub}, found {}",
                info.subsystem
            ));
        }
    }
    if (info.major_subsystem_version, info.minor_subsystem_version) > (6, 1) {
        violations.push(format!(
            "Subsystem version {}.{:02} exceeds Windows 7 (6.01)",
            info.major_subsystem_version, info.minor_subsystem_version
        ));
    }

    for (dll, funcs) in &info.imports {
        let forbidden_dll = dll.starts_with("api-ms-win-")
            || dll.starts_with("ext-ms-win-")
            || dll == "combase.dll"
            || dll == "bcryptprimitives.dll"
            || dll == "ucrtbase.dll"
            || dll.starts_with("vcruntime")
            || dll.starts_with("msvcp");
        if forbidden_dll {
            violations.push(format!(
                "Forbidden non-Win7 or dynamic-CRT DLL import: {dll} ({})",
                funcs.join(", ")
            ));
        }
        for func in funcs {
            if FORBIDDEN_WIN8_PLUS_IMPORTS
                .iter()
                .any(|&f| f.eq_ignore_ascii_case(func))
            {
                // Allow ole32!CoCreateFreeThreadedMarshaler if somehow statically imported from ole32
                if dll == "ole32.dll" && func.eq_ignore_ascii_case("CoCreateFreeThreadedMarshaler")
                {
                    continue;
                }
                violations.push(format!(
                    "Forbidden Windows 8+/10+ function import: {dll}!{func}"
                ));
            }
        }
    }

    violations
}
