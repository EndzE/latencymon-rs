use crate::pe_meta::{PeMetadataCache, normalize_nt_path};
use latencymon_core::DriverRow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelModuleRange {
    pub base: u64,
    pub end: u64,
    pub driver_index: usize,
}

/// Fast O(log N) kernel virtual address -> driver index resolver (used by Phase 2 ETW ISR/DPC decoding).
#[derive(Debug, Clone, Default)]
pub struct ModuleResolver {
    ranges: Vec<KernelModuleRange>,
}

impl ModuleResolver {
    pub fn from_ranges(mut ranges: Vec<KernelModuleRange>) -> Self {
        ranges.sort_unstable_by_key(|r| r.base);
        Self { ranges }
    }

    pub fn ranges(&self) -> &[KernelModuleRange] {
        &self.ranges
    }

    pub fn resolve(&self, address: u64) -> Option<usize> {
        let idx = self.ranges.partition_point(|r| r.base <= address);
        if idx == 0 {
            return None;
        }
        let candidate = &self.ranges[idx - 1];
        if address < candidate.end {
            Some(candidate.driver_index)
        } else {
            None
        }
    }
}

/// Enumerates all currently loaded kernel-mode drivers via `ntdll!NtQuerySystemInformation(SystemModuleInformation)`.
pub fn enumerate_loaded_drivers() -> (Vec<DriverRow>, ModuleResolver) {
    #[cfg(windows)]
    {
        use std::sync::OnceLock;
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        use windows::core::{PCSTR, PCWSTR};

        type NtQuerySystemInformationFn = unsafe extern "system" fn(
            system_information_class: u32,
            system_information: *mut core::ffi::c_void,
            system_information_length: u32,
            return_length: *mut u32,
        ) -> i32;

        #[repr(C)]
        struct RtlProcessModuleInformation {
            section: *mut core::ffi::c_void,
            mapped_base: *mut core::ffi::c_void,
            image_base: *mut core::ffi::c_void,
            image_size: u32,
            flags: u32,
            load_order_index: u16,
            init_order_index: u16,
            load_count: u16,
            offset_to_file_name: u16,
            full_path_name: [u8; 256],
        }

        const SYSTEM_MODULE_INFORMATION: u32 = 11;
        const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

        static NT_QUERY_FN: OnceLock<Option<NtQuerySystemInformationFn>> = OnceLock::new();

        unsafe {
            let Some(nt_query) = *NT_QUERY_FN.get_or_init(|| {
                let ntdll_name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
                let h_ntdll = GetModuleHandleW(PCWSTR(ntdll_name.as_ptr())).ok()?;
                let proc_addr =
                    GetProcAddress(h_ntdll, PCSTR(c"NtQuerySystemInformation".as_ptr().cast()))?;
                let f: NtQuerySystemInformationFn =
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQuerySystemInformationFn>(proc_addr);
                Some(f)
            }) else {
                return (Vec::new(), ModuleResolver::default());
            };

            let mut buf_size = 128 * 1024usize;
            // Use Vec<u64> so the allocation is guaranteed 8-byte aligned for RtlProcessModuleInformation.
            let mut buffer: Vec<u64> = vec![0u64; buf_size.div_ceil(8)];
            let mut ret_len = 0u32;
            let mut succeeded = false;

            for _ in 0..6 {
                let byte_len = (buffer.len() * 8) as u32;
                let status = nt_query(
                    SYSTEM_MODULE_INFORMATION,
                    buffer.as_mut_ptr().cast::<core::ffi::c_void>(),
                    byte_len,
                    &mut ret_len,
                );
                if status == STATUS_INFO_LENGTH_MISMATCH {
                    buf_size = (ret_len as usize).max(buf_size * 2) + 8192;
                    buffer.resize(buf_size.div_ceil(8), 0);
                    continue;
                }
                if status < 0 {
                    return (Vec::new(), ModuleResolver::default());
                }
                succeeded = true;
                break;
            }

            if !succeeded {
                return (Vec::new(), ModuleResolver::default());
            }

            let raw_bytes =
                std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), buffer.len() * 8);
            if raw_bytes.len() < std::mem::size_of::<usize>() {
                return (Vec::new(), ModuleResolver::default());
            }

            let count =
                u32::from_ne_bytes([raw_bytes[0], raw_bytes[1], raw_bytes[2], raw_bytes[3]])
                    as usize;
            let header_size = std::mem::align_of::<RtlProcessModuleInformation>();
            let entry_size = std::mem::size_of::<RtlProcessModuleInformation>();

            let mut drivers = Vec::with_capacity(count);
            let mut ranges = Vec::with_capacity(count);
            let mut pe_cache = PeMetadataCache::default();

            for i in 0..count {
                let offset = header_size + i * entry_size;
                if offset + entry_size > raw_bytes.len() {
                    break;
                }
                let entry =
                    &*(raw_bytes.as_ptr().add(offset) as *const RtlProcessModuleInformation);
                let nul_pos = entry
                    .full_path_name
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(entry.full_path_name.len());
                let raw_path = String::from_utf8_lossy(&entry.full_path_name[..nul_pos]).to_string();
                let name_offset = (entry.offset_to_file_name as usize).min(nul_pos);
                let file_name = String::from_utf8_lossy(&entry.full_path_name[name_offset..nul_pos])
                    .to_string();
                let full_path = normalize_nt_path(&raw_path);
                let meta = pe_cache.get_or_read(&full_path);

                let base = entry.image_base as usize as u64;
                let end = base.saturating_add(entry.image_size as u64);
                let idx = drivers.len();

                drivers.push(DriverRow {
                    file_name: if file_name.is_empty() {
                        full_path.clone()
                    } else {
                        file_name
                    },
                    full_path,
                    description: meta.description,
                    company: meta.company,
                    version: meta.version,
                    base_address: base,
                    ..Default::default()
                });

                if base != 0 && end > base {
                    ranges.push(KernelModuleRange {
                        base,
                        end,
                        driver_index: idx,
                    });
                }
            }

            (drivers, ModuleResolver::from_ranges(ranges))
        }
    }
    #[cfg(not(windows))]
    {
        (Vec::new(), ModuleResolver::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_resolver_handles_boundaries_and_gaps() {
        let resolver = ModuleResolver::from_ranges(vec![
            KernelModuleRange {
                base: 0xFFFF_F800_2000,
                end: 0xFFFF_F800_4000,
                driver_index: 2,
            },
            KernelModuleRange {
                base: 0xFFFF_F800_0000,
                end: 0xFFFF_F800_1000,
                driver_index: 1,
            },
        ]);

        assert_eq!(resolver.resolve(0xFFFF_F7FF_FFFF), None);
        assert_eq!(resolver.resolve(0xFFFF_F800_0000), Some(1));
        assert_eq!(resolver.resolve(0xFFFF_F800_0FFF), Some(1));
        assert_eq!(resolver.resolve(0xFFFF_F800_1000), None);
        assert_eq!(resolver.resolve(0xFFFF_F800_2500), Some(2));
        assert_eq!(resolver.resolve(0xFFFF_F800_4000), None);
    }
}
