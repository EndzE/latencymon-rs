use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Default)]
pub struct PeVersionMetadata {
    pub description: String,
    pub company: String,
    pub version: String,
}

/// Converts NT kernel/device paths (`\SystemRoot\...`, `\??\...`, `\Device\HarddiskVolume3\...`)
/// into standard Win32 paths usable by File Explorer and `GetFileVersionInfoW`.
pub fn normalize_nt_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let win_dir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());

    if let Some(rest) = strip_prefix_ascii_ci(trimmed, r"\SystemRoot\") {
        return format!(r"{win_dir}\{rest}");
    }
    if let Some(rest) = strip_prefix_ascii_ci(trimmed, r"\??\") {
        return rest.to_string();
    }
    if let Some(rest) = strip_prefix_ascii_ci(trimmed, r"System32\") {
        return format!(r"{win_dir}\System32\{rest}");
    }
    if trimmed.starts_with(r"\Device\") {
        for (dev_prefix, drive) in device_drive_map() {
            if let Some(rest) = strip_prefix_ascii_ci(trimmed, dev_prefix)
                && (rest.is_empty() || rest.starts_with('\\'))
            {
                return format!("{drive}{rest}");
            }
        }
    }
    trimmed.to_string()
}

fn strip_prefix_ascii_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn device_drive_map() -> &'static Vec<(String, String)> {
    static MAP: OnceLock<Vec<(String, String)>> = OnceLock::new();
    MAP.get_or_init(|| {
        #[cfg(windows)]
        {
            use std::ffi::OsStr;
            use std::os::windows::ffi::OsStrExt;
            use windows::Win32::Storage::FileSystem::QueryDosDeviceW;
            use windows::core::PCWSTR;

            let mut out = Vec::new();
            let mut buf = vec![0u16; 512];
            for letter in b'A'..=b'Z' {
                let drive = format!("{}:", letter as char);
                let wide: Vec<u16> = OsStr::new(&drive).encode_wide().chain([0]).collect();
                let len = unsafe { QueryDosDeviceW(PCWSTR(wide.as_ptr()), Some(&mut buf)) };
                if len > 0 {
                    let end = buf.iter().position(|&c| c == 0).unwrap_or(len as usize);
                    let dev = String::from_utf16_lossy(&buf[..end]);
                    if !dev.is_empty() {
                        out.push((dev, drive));
                    }
                }
            }
            out
        }
        #[cfg(not(windows))]
        {
            Vec::new()
        }
    })
}

/// Reads PE version resources (`FileDescription`, `CompanyName`, `FileVersion`) from a Win32 path.
pub fn read_pe_version_info(path: &str) -> PeVersionMetadata {
    if path.trim().is_empty() {
        return PeVersionMetadata::default();
    }

    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
        };
        use windows::core::PCWSTR;

        let wide_path: Vec<u16> = OsStr::new(path).encode_wide().chain([0]).collect();
        unsafe {
            let mut handle = 0u32;
            let size = GetFileVersionInfoSizeW(PCWSTR(wide_path.as_ptr()), Some(&mut handle));
            if size == 0 {
                return PeVersionMetadata::default();
            }
            let mut data = vec![0u8; size as usize];
            if GetFileVersionInfoW(
                PCWSTR(wide_path.as_ptr()),
                Some(0),
                size,
                data.as_mut_ptr() as *mut core::ffi::c_void,
            )
            .is_err()
            {
                return PeVersionMetadata::default();
            }

            // Query translation table (\VarFileInfo\Translation) to find primary lang/codepage.
            let mut codepages: Vec<(u16, u16)> = Vec::new();
            let trans_query: Vec<u16> = OsStr::new(r"\VarFileInfo\Translation")
                .encode_wide()
                .chain([0])
                .collect();
            let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
            let mut len = 0u32;
            if VerQueryValueW(
                data.as_ptr() as *const core::ffi::c_void,
                PCWSTR(trans_query.as_ptr()),
                &mut ptr,
                &mut len,
            )
            .as_bool()
                && !ptr.is_null()
                && len >= 4
            {
                let pairs = std::slice::from_raw_parts(ptr as *const u16, (len as usize) / 2);
                let (chunks, _) = pairs.as_chunks::<2>();
                for &[lang, cp] in chunks {
                    codepages.push((lang, cp));
                }
            }
            // Common English fallbacks
            codepages.push((0x0409, 0x04B0));
            codepages.push((0x0409, 0x04E4));

            let query_field = |field: &str| -> String {
                for &(lang, cp) in &codepages {
                    let sub = format!(r"\StringFileInfo\{lang:04x}{cp:04x}\{field}");
                    let wsub: Vec<u16> = OsStr::new(&sub).encode_wide().chain([0]).collect();
                    let mut vptr: *mut core::ffi::c_void = std::ptr::null_mut();
                    let mut vlen = 0u32;
                    if VerQueryValueW(
                        data.as_ptr() as *const core::ffi::c_void,
                        PCWSTR(wsub.as_ptr()),
                        &mut vptr,
                        &mut vlen,
                    )
                    .as_bool()
                        && !vptr.is_null()
                        && vlen > 0
                    {
                        let slice = std::slice::from_raw_parts(vptr as *const u16, vlen as usize);
                        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                        let s = String::from_utf16_lossy(&slice[..end]).trim().to_string();
                        if !s.is_empty() {
                            return s;
                        }
                    }
                }
                String::new()
            };

            PeVersionMetadata {
                description: query_field("FileDescription"),
                company: query_field("CompanyName"),
                version: query_field("FileVersion"),
            }
        }
    }
    #[cfg(not(windows))]
    {
        PeVersionMetadata::default()
    }
}

/// Simple per-pass cache avoiding repeated PE header reads for duplicate image paths.
#[derive(Default)]
pub struct PeMetadataCache {
    entries: HashMap<String, PeVersionMetadata>,
}

impl PeMetadataCache {
    pub fn get_or_read(&mut self, path: &str) -> PeVersionMetadata {
        let key = path.to_ascii_lowercase();
        if let Some(cached) = self.entries.get(&key) {
            return cached.clone();
        }
        let meta = read_pe_version_info(path);
        self.entries.insert(key, meta.clone());
        meta
    }
}
