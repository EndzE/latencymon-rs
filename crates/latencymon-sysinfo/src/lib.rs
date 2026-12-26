pub mod drivers;
pub mod pe_meta;
pub mod processes;
pub mod smbios;

pub use drivers::{KernelModuleRange, ModuleResolver, enumerate_loaded_drivers};
pub use pe_meta::{PeMetadataCache, PeVersionMetadata, normalize_nt_path, read_pe_version_info};
pub use processes::{
    enumerate_running_processes, enumerate_thread_to_pid_map, resolve_pid_from_tid,
};
pub use smbios::{SmbiosInfo, parse_smbios_tables, query_smbios_info};

use latencymon_core::{
    CoreEfficiency, CpuRow, CpuSpeedCheck, DriverRow, ProcessRow, SystemInfo,
};
use raw_cpuid::CpuId;

#[derive(Debug, Clone)]
pub struct StartupInventory {
    pub system_info: SystemInfo,
    pub cpu_speed: CpuSpeedCheck,
    pub cpus: Vec<CpuRow>,
    pub drivers: Vec<DriverRow>,
    pub processes: Vec<ProcessRow>,
}

/// Fast synchronous baseline used before the background inventory thread finishes (~1 ms).
pub fn collect_basic_system_info() -> SystemInfo {
    let cpuid = CpuId::new();
    let cpu_model = cpuid
        .get_processor_brand_string()
        .map(|b| b.as_str().trim().to_string())
        .unwrap_or_else(|| "Unknown x86_64 Processor".to_string());

    let logical_cpus = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);

    let computer_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "LOCALHOST".into());
    let total_ram_mb = query_total_ram_mb();

    SystemInfo {
        computer_name,
        os_name: "Windows".into(),
        os_version: "Detecting...".into(),
        hardware_vendor: String::new(),
        hardware_model: String::new(),
        bios_version: String::new(),
        cpu_model,
        physical_cores: (logical_cpus / 2).max(1),
        logical_cpus,
        total_ram_mb,
        active_power_plan: String::new(),
        timer_resolution_us: None,
    }
}

pub fn initial_cpu_rows(logical_cpus: u32, excluded: &[u32]) -> Vec<CpuRow> {
    (0..logical_cpus)
        .map(|idx| CpuRow {
            cpu_index: idx,
            group: (idx / 64) as u16,
            group_number: (idx % 64) as u8,
            monitored: !excluded.contains(&idx),
            efficiency: CoreEfficiency::Standard,
            ..Default::default()
        })
        .collect()
}

/// Full Phase 1 startup inventory intended to run on a background thread right after window open:
/// - `RtlGetVersion` + Registry DisplayVersion/UBR
/// - Raw SMBIOS motherboard & BIOS
/// - `GetLogicalProcessorInformationEx` physical cores + hybrid P/E-core efficiency classes
/// - `CallNtPowerInformation` nominal MHz
/// - `PowerGetActiveScheme` active power plan
/// - `NtQueryTimerResolution` current system timer resolution
/// - Full loaded kernel driver list + running process list with PE `FileVersionInfo`
pub fn collect_startup_inventory(
    excluded_cpus: &[u32],
    retrieve_drivers_and_processes: bool,
) -> StartupInventory {
    let cpuid = CpuId::new();
    let cpu_model = cpuid
        .get_processor_brand_string()
        .map(|b| b.as_str().trim().to_string())
        .unwrap_or_else(|| "Unknown x86_64 Processor".to_string());

    let computer_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "LOCALHOST".into());
    let (os_name, os_version) = query_windows_os_version();
    let smbios = query_smbios_info();
    let (hardware_vendor, hardware_model) = smbios.display_vendor_and_model();
    let bios_version = smbios.display_bios();
    let (physical_cores, cpus) = query_cpu_topology(excluded_cpus);
    let logical_cpus = cpus.len().max(1) as u32;
    let total_ram_mb = query_total_ram_mb();
    let active_power_plan = query_active_power_plan();
    let timer_resolution_us = query_timer_resolution_us();
    let reported_mhz = query_processor_power_mhz(logical_cpus)
        .map(|(max_mhz, _)| max_mhz)
        .unwrap_or(0);

    let (drivers, processes) = if retrieve_drivers_and_processes {
        let (drvs, _resolver) = enumerate_loaded_drivers();
        let procs = enumerate_running_processes();
        (drvs, procs)
    } else {
        (Vec::new(), Vec::new())
    };

    StartupInventory {
        system_info: SystemInfo {
            computer_name,
            os_name,
            os_version,
            hardware_vendor,
            hardware_model,
            bios_version,
            cpu_model,
            physical_cores,
            logical_cpus,
            total_ram_mb,
            active_power_plan,
            timer_resolution_us,
        },
        cpu_speed: CpuSpeedCheck {
            reported_mhz,
            measured_mhz: None,
            throttling_suspected: false,
        },
        cpus,
        drivers,
        processes,
    }
}

/// Returns whether the current process token is elevated (Administrator).
pub fn is_process_elevated() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{
            GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
        };
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return false;
            }
            let mut elevation = TOKEN_ELEVATION::default();
            let mut ret_len = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            )
            .is_ok();
            let _ = CloseHandle(token);
            ok && elevation.TokenIsElevated != 0
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn query_total_ram_mb() -> u64 {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut mem = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe {
            if GlobalMemoryStatusEx(&mut mem).is_ok() {
                return mem.ullTotalPhys / (1024 * 1024);
            }
        }
        0
    }
    #[cfg(not(windows))]
    {
        0
    }
}

fn query_windows_os_version() -> (String, String) {
    #[cfg(windows)]
    {
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        use windows::Win32::System::Registry::{
            HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
            RegQueryValueExW,
        };
        use windows::core::{PCSTR, PCWSTR};

        #[repr(C)]
        struct RtlOsVersionInfoW {
            dw_os_version_info_size: u32,
            dw_major_version: u32,
            dw_minor_version: u32,
            dw_build_number: u32,
            dw_platform_id: u32,
            sz_csd_version: [u16; 128],
        }
        type RtlGetVersionFn = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;

        let (mut major, mut minor, mut build) = (10u32, 0u32, 0u32);
        unsafe {
            let ntdll: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
            if let Ok(h) = GetModuleHandleW(PCWSTR(ntdll.as_ptr()))
                && let Some(p) = GetProcAddress(h, PCSTR(c"RtlGetVersion".as_ptr().cast()))
            {
                let rtl_get_version: RtlGetVersionFn = std::mem::transmute(p);
                let mut info = RtlOsVersionInfoW {
                    dw_os_version_info_size: std::mem::size_of::<RtlOsVersionInfoW>() as u32,
                    dw_major_version: 0,
                    dw_minor_version: 0,
                    dw_build_number: 0,
                    dw_platform_id: 0,
                    sz_csd_version: [0; 128],
                };
                if rtl_get_version(&mut info) == 0 {
                    major = info.dw_major_version;
                    minor = info.dw_minor_version;
                    build = info.dw_build_number;
                }
            }
        }

        let read_reg_str = |hkey: HKEY, name: &str| -> String {
            let wname: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let mut buf = vec![0u8; 512];
            let mut len = buf.len() as u32;
            let mut ty = REG_VALUE_TYPE::default();
            unsafe {
                if RegQueryValueExW(
                    hkey,
                    PCWSTR(wname.as_ptr()),
                    None,
                    Some(&mut ty),
                    Some(buf.as_mut_ptr()),
                    Some(&mut len),
                )
                .is_ok()
                    && len >= 2
                {
                    let (chunks, _) = buf[..len as usize].as_chunks::<2>();
                    let u16s: Vec<u16> = chunks
                        .iter()
                        .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
                        .collect();
                    let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
                    return String::from_utf16_lossy(&u16s[..end]).trim().to_string();
                }
            }
            String::new()
        };

        let read_reg_u32 = |hkey: HKEY, name: &str| -> Option<u32> {
            let wname: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let mut val = 0u32;
            let mut len = 4u32;
            let mut ty = REG_VALUE_TYPE::default();
            unsafe {
                if RegQueryValueExW(
                    hkey,
                    PCWSTR(wname.as_ptr()),
                    None,
                    Some(&mut ty),
                    Some(&mut val as *mut u32 as *mut u8),
                    Some(&mut len),
                )
                .is_ok()
                {
                    return Some(val);
                }
            }
            None
        };

        let mut display_ver = String::new();
        let mut edition = String::new();
        let mut ubr = None;

        unsafe {
            let subkey: Vec<u16> =
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\0".encode_utf16().collect();
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
            .is_ok()
            {
                display_ver = read_reg_str(hkey, "DisplayVersion");
                edition = read_reg_str(hkey, "EditionID");
                ubr = read_reg_u32(hkey, "UBR");
                let _ = RegCloseKey(hkey);
            }
        }

        let family = if major == 10 && build >= 22000 {
            "Windows 11"
        } else {
            "Windows 10"
        };
        let os_name = if edition.is_empty() {
            family.to_string()
        } else {
            format!("{family} {edition}")
        };
        let build_str = match ubr {
            Some(u) => format!("{major}.{minor} build {build}.{u}"),
            None => format!("{major}.{minor} build {build}"),
        };
        let os_version = if display_ver.is_empty() {
            build_str
        } else {
            format!("{display_ver} ({build_str})")
        };
        (os_name, os_version)
    }
    #[cfg(not(windows))]
    {
        ("Non-Windows".into(), "N/A".into())
    }
}

fn query_cpu_topology(excluded_cpus: &[u32]) -> (u32, Vec<CpuRow>) {
    let logical_fallback = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);

    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{
            GetLogicalProcessorInformationEx, RelationProcessorCore,
            SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
        };

        unsafe {
            let mut len = 0u32;
            let _ = GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len);
            if len == 0 {
                return (
                    (logical_fallback / 2).max(1),
                    initial_cpu_rows(logical_fallback, excluded_cpus),
                );
            }
            // Use Vec<u64> so the buffer is guaranteed 8-byte aligned for
            // SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX.
            let mut buf = vec![0u64; (len as usize).div_ceil(8)];
            if GetLogicalProcessorInformationEx(
                RelationProcessorCore,
                Some(buf.as_mut_ptr().cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()),
                &mut len,
            )
            .is_err()
            {
                return (
                    (logical_fallback / 2).max(1),
                    initial_cpu_rows(logical_fallback, excluded_cpus),
                );
            }

            let raw_bytes =
                std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), len as usize);
            let mut physical_cores = 0u32;
            // (group, group_number, efficiency_class)
            let mut cpu_entries: Vec<(u16, u8, u8)> = Vec::new();
            let mut offset = 0usize;

            // Note: SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX is a variable-length struct whose
            // union size (~80 bytes) is LARGER than an actual RelationProcessorCore record (~48 bytes).
            // Checking `offset + size_of::<...> <= len` drops the final core! Always validate against
            // the 8-byte header (Relationship + Size) and `info.Size` instead.
            while offset + 8 <= raw_bytes.len() {
                let info = &*(raw_bytes.as_ptr().add(offset)
                    as *const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX);
                let rec_size = info.Size as usize;
                if rec_size < 8 || offset + rec_size > raw_bytes.len() {
                    break;
                }
                if info.Relationship == RelationProcessorCore {
                    physical_cores += 1;
                    let proc = &info.Anonymous.Processor;
                    let eff_class = proc.EfficiencyClass;
                    let group_count = proc.GroupCount as usize;
                    let masks = std::slice::from_raw_parts(proc.GroupMask.as_ptr(), group_count);
                    for gm in masks {
                        let mask = gm.Mask as u64;
                        for bit in 0..64u8 {
                            if (mask & (1u64 << bit)) != 0 {
                                cpu_entries.push((gm.Group, bit, eff_class));
                            }
                        }
                    }
                }
                offset += rec_size;
            }

            if cpu_entries.is_empty() {
                return (
                    (logical_fallback / 2).max(1),
                    initial_cpu_rows(logical_fallback, excluded_cpus),
                );
            }

            // Sort by (group, number) so enumerated indices 0..N match Windows ETW's
            // contiguous KeGetProcessorIndexFromNumber / BufferContext.ProcessorIndex order.
            cpu_entries.sort_unstable_by_key(|&(group, num, _)| (group, num));
            let min_class = cpu_entries.iter().map(|&(_, _, c)| c).min().unwrap_or(0);
            let max_class = cpu_entries.iter().map(|&(_, _, c)| c).max().unwrap_or(0);
            let is_hybrid = max_class > min_class;

            let rows = cpu_entries
                .into_iter()
                .enumerate()
                .map(|(i, (group, group_number, eff))| {
                    let cpu_index = i as u32;
                    let efficiency = if !is_hybrid {
                        CoreEfficiency::Standard
                    } else if eff == max_class {
                        CoreEfficiency::Performance
                    } else {
                        CoreEfficiency::Efficiency
                    };
                    CpuRow {
                        cpu_index,
                        group,
                        group_number,
                        monitored: !excluded_cpus.contains(&cpu_index),
                        efficiency,
                        ..Default::default()
                    }
                })
                .collect();

            (physical_cores.max(1), rows)
        }
    }
    #[cfg(not(windows))]
    {
        (
            (logical_fallback / 2).max(1),
            initial_cpu_rows(logical_fallback, excluded_cpus),
        )
    }
}

/// Queries `(max_nominal_mhz, max_current_mhz)` across logical processors via
/// `CallNtPowerInformation(ProcessorInformation)`. Shared by startup inventory and CPU speed check.
pub fn query_processor_power_mhz(logical_cpus: u32) -> Option<(u32, u32)> {
    #[cfg(windows)]
    {
        use windows::Win32::System::Power::{CallNtPowerInformation, ProcessorInformation};

        #[repr(C)]
        #[derive(Default, Clone, Copy)]
        struct ProcessorPowerInformation {
            number: u32,
            max_mhz: u32,
            current_mhz: u32,
            mhz_limit: u32,
            max_idle_state: u32,
            current_idle_state: u32,
        }

        let detected_cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let count = detected_cpus.max(logical_cpus as usize).clamp(1, 512);
        let mut out = vec![ProcessorPowerInformation::default(); count];
        let status = unsafe {
            CallNtPowerInformation(
                ProcessorInformation,
                None,
                0,
                Some(out.as_mut_ptr().cast::<core::ffi::c_void>()),
                (out.len() * std::mem::size_of::<ProcessorPowerInformation>()) as u32,
            )
        };
        if status.0 == 0 {
            let max_mhz = out.iter().map(|p| p.max_mhz).max().unwrap_or(0);
            let current_mhz = out.iter().map(|p| p.current_mhz).max().unwrap_or(0);
            return Some((max_mhz, current_mhz));
        }
        None
    }
    #[cfg(not(windows))]
    {
        let _ = logical_cpus;
        None
    }
}

fn query_active_power_plan() -> String {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::System::Power::{PowerGetActiveScheme, PowerReadFriendlyName};

        unsafe {
            let mut guid_ptr: *mut windows::core::GUID = std::ptr::null_mut();
            if PowerGetActiveScheme(None, &mut guid_ptr).is_err() || guid_ptr.is_null() {
                return String::new();
            }
            let guid = *guid_ptr;
            let _ = LocalFree(Some(HLOCAL(guid_ptr as *mut core::ffi::c_void)));

            let mut buf_size = 0u32;
            let _ = PowerReadFriendlyName(None, Some(&guid), None, None, None, &mut buf_size);
            if buf_size < 2 {
                return String::new();
            }
            let mut buf = vec![0u8; buf_size as usize];
            if PowerReadFriendlyName(
                None,
                Some(&guid),
                None,
                None,
                Some(buf.as_mut_ptr()),
                &mut buf_size,
            )
            .is_ok()
            {
                let (chunks, _) = buf[..buf_size as usize].as_chunks::<2>();
                let u16s: Vec<u16> = chunks
                    .iter()
                    .map(|&[lo, hi]| u16::from_le_bytes([lo, hi]))
                    .collect();
                let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
                return String::from_utf16_lossy(&u16s[..end]).trim().to_string();
            }
            String::new()
        }
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

fn query_timer_resolution_us() -> Option<f64> {
    #[cfg(windows)]
    {
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        use windows::core::{PCSTR, PCWSTR};

        type NtQueryTimerResolutionFn =
            unsafe extern "system" fn(min: *mut u32, max: *mut u32, current: *mut u32) -> i32;

        unsafe {
            let ntdll: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
            let h = GetModuleHandleW(PCWSTR(ntdll.as_ptr())).ok()?;
            let p = GetProcAddress(h, PCSTR(c"NtQueryTimerResolution".as_ptr().cast()))?;
            let f: NtQueryTimerResolutionFn = std::mem::transmute(p);
            let (mut min, mut max, mut cur) = (0u32, 0u32, 0u32);
            if f(&mut min, &mut max, &mut cur) == 0 && cur > 0 {
                // Units are 100ns -> divide by 10.0 to get microseconds
                return Some(cur as f64 / 10.0);
            }
            None
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(all(test, windows))]
mod live_tests {
    use super::*;

    #[test]
    fn live_startup_inventory_populates_real_windows_data() {
        let inv = collect_startup_inventory(&[], true);
        assert!(!inv.system_info.os_name.is_empty());
        assert!(!inv.system_info.os_version.is_empty());
        let expected_logical = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1);
        assert_eq!(
            inv.system_info.logical_cpus, expected_logical,
            "logical CPU count should match OS available_parallelism"
        );
        assert_eq!(inv.cpus.len() as u32, expected_logical);
        assert!(inv.system_info.total_ram_mb >= 512);
        assert!(
            inv.drivers.len() > 20,
            "expected >20 loaded kernel drivers, got {}",
            inv.drivers.len()
        );
        assert!(
            inv.processes.len() > 10,
            "expected >10 running processes, got {}",
            inv.processes.len()
        );
        for p in inv
            .processes
            .iter()
            .filter(|p| p.image_name.eq_ignore_ascii_case("svchost.exe"))
        {
            assert!(
                !p.description.is_empty(),
                "svchost.exe PID {} missing description (path: {:?})",
                p.pid,
                p.full_path
            );
            assert!(
                !p.company.is_empty(),
                "svchost.exe PID {} missing company",
                p.pid
            );
        }
    }
}
