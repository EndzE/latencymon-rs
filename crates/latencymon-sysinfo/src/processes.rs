use crate::pe_meta::{PeMetadataCache, PeVersionMetadata, normalize_nt_path};
use latencymon_core::ProcessRow;
use std::collections::HashMap;
use std::path::Path;

/// Queries the kernel directly for a process's full NT image path via
/// `ntdll!NtQuerySystemInformation(SystemProcessIdInformation = 88)`.
/// Works even for Protected Process Light (PPL) and SYSTEM processes like `svchost.exe`,
/// `csrss.exe`, `lsass.exe`, and `MsMpEng.exe` where `OpenProcess` returns `ACCESS_DENIED`.
#[cfg(windows)]
fn query_image_path_via_nt(pid: u32) -> Option<String> {
    use std::sync::OnceLock;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::core::{PCSTR, PCWSTR};

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *mut u16,
    }

    #[repr(C)]
    struct SystemProcessIdInformation {
        process_id: *mut core::ffi::c_void,
        image_name: UnicodeString,
    }

    type NtQuerySystemInformationFn = unsafe extern "system" fn(
        system_information_class: u32,
        system_information: *mut core::ffi::c_void,
        system_information_length: u32,
        return_length: *mut u32,
    ) -> i32;

    const SYSTEM_PROCESS_ID_INFORMATION: u32 = 88;
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;

    static NT_QUERY_FN: OnceLock<Option<NtQuerySystemInformationFn>> = OnceLock::new();

    unsafe {
        let nt_query = (*NT_QUERY_FN.get_or_init(|| {
            let ntdll_name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
            let h_ntdll = GetModuleHandleW(PCWSTR(ntdll_name.as_ptr())).ok()?;
            let proc_addr =
                GetProcAddress(h_ntdll, PCSTR(c"NtQuerySystemInformation".as_ptr().cast()))?;
            let f: NtQuerySystemInformationFn =
                std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQuerySystemInformationFn>(proc_addr);
            Some(f)
        }))?;

        let mut buf: Vec<u16> = vec![0u16; 512];
        for _ in 0..3 {
            let mut info = SystemProcessIdInformation {
                process_id: pid as usize as *mut core::ffi::c_void,
                image_name: UnicodeString {
                    length: 0,
                    maximum_length: (buf.len() * 2) as u16,
                    buffer: buf.as_mut_ptr(),
                },
            };
            let mut ret_len = 0u32;
            let status = nt_query(
                SYSTEM_PROCESS_ID_INFORMATION,
                &mut info as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<SystemProcessIdInformation>() as u32,
                &mut ret_len,
            );
            if status == STATUS_INFO_LENGTH_MISMATCH && info.image_name.maximum_length > 0 {
                let needed_u16 = (info.image_name.maximum_length as usize / 2) + 16;
                buf.resize(needed_u16.min(16384), 0);
                continue;
            }
            if status >= 0 && info.image_name.length >= 2 {
                let char_len = (info.image_name.length as usize / 2).min(buf.len());
                let raw = String::from_utf16_lossy(&buf[..char_len]);
                let norm = normalize_nt_path(&raw);
                if !norm.is_empty() {
                    return Some(norm);
                }
            }
            break;
        }
    }
    None
}

fn known_pseudo_process_meta(pid: u32, image_name: &str) -> Option<PeVersionMetadata> {
    let lower = image_name.to_ascii_lowercase();
    if pid == 0 || lower == "system idle process" {
        return Some(PeVersionMetadata {
            description: "System Idle Process".into(),
            company: "Microsoft Corporation".into(),
            version: String::new(),
        });
    }
    if pid == 4 || lower == "system" {
        return Some(PeVersionMetadata {
            description: "NT Kernel & System".into(),
            company: "Microsoft Corporation".into(),
            version: String::new(),
        });
    }
    match lower.as_str() {
        "registry" => Some(PeVersionMetadata {
            description: "Windows Registry Kernel Process".into(),
            company: "Microsoft Corporation".into(),
            version: String::new(),
        }),
        "memory compression" | "memcompression" => Some(PeVersionMetadata {
            description: "Windows Memory Compression".into(),
            company: "Microsoft Corporation".into(),
            version: String::new(),
        }),
        "secure system" => Some(PeVersionMetadata {
            description: "Virtualization-Based Security Kernel".into(),
            company: "Microsoft Corporation".into(),
            version: String::new(),
        }),
        "vmmem" | "vmmemwsl" => Some(PeVersionMetadata {
            description: "Virtual Machine Memory Process".into(),
            company: "Microsoft Corporation".into(),
            version: String::new(),
        }),
        _ => None,
    }
}

/// Enumerates all active Windows processes with executable paths and cached PE FileVersionInfo.
/// Uses `OpenProcess` -> `NtQuerySystemInformation(SystemProcessIdInformation)` -> `System32` /
/// sibling-image fallback so protected/SYSTEM processes (e.g., all `svchost.exe` instances) get
/// complete paths, descriptions, companies, and icons.
pub fn enumerate_running_processes() -> Vec<ProcessRow> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        };
        use windows::core::PWSTR;

        let win_dir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let mut raw_entries: Vec<(u32, String, String)> = Vec::with_capacity(256);
        let mut known_paths_by_name: HashMap<String, String> = HashMap::new();
        let mut path_buf = vec![0u16; 1024];

        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return Vec::new();
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };

            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let pid = entry.th32ProcessID;
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let image_name = String::from_utf16_lossy(&entry.szExeFile[..end]);

                    let mut full_path = String::new();
                    if pid > 4 {
                        // 1. Standard Win32 query (fast for same-privilege processes)
                        if let Ok(handle) =
                            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                        {
                            let mut size = path_buf.len() as u32;
                            if QueryFullProcessImageNameW(
                                handle,
                                PROCESS_NAME_WIN32,
                                PWSTR(path_buf.as_mut_ptr()),
                                &mut size,
                            )
                            .is_ok()
                            {
                                let raw = String::from_utf16_lossy(&path_buf[..size as usize]);
                                full_path = normalize_nt_path(&raw);
                            }
                            let _ = CloseHandle(handle);
                        }

                        // 2. Kernel PID-info fallback (works for PPL / SYSTEM svchost.exe without OpenProcess)
                        if full_path.is_empty()
                            && let Some(nt_path) = query_image_path_via_nt(pid)
                        {
                            full_path = nt_path;
                        }

                        // 3. System32 fallback for protected Windows executables
                        if full_path.is_empty() && image_name.to_ascii_lowercase().ends_with(".exe")
                        {
                            let candidate = format!(r"{win_dir}\System32\{image_name}");
                            if Path::new(&candidate).exists() {
                                full_path = candidate;
                            }
                        }

                        if !full_path.is_empty() {
                            known_paths_by_name
                                .entry(image_name.to_ascii_lowercase())
                                .or_insert_with(|| full_path.clone());
                        }
                    }

                    raw_entries.push((pid, image_name, full_path));

                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }

        let mut pe_cache = PeMetadataCache::default();
        let mut processes = Vec::with_capacity(raw_entries.len());

        for (pid, image_name, mut full_path) in raw_entries {
            // 4. Sibling fallback: if another instance of the exact same exe resolved, inherit its path
            if full_path.is_empty()
                && pid > 4
                && let Some(sibling_path) = known_paths_by_name.get(&image_name.to_ascii_lowercase())
            {
                full_path = sibling_path.clone();
            }

            let meta = if !full_path.is_empty() {
                pe_cache.get_or_read(&full_path)
            } else {
                known_pseudo_process_meta(pid, &image_name).unwrap_or_default()
            };

            processes.push(ProcessRow {
                pid,
                image_name,
                full_path,
                description: meta.description,
                company: meta.company,
                version: meta.version,
                ..Default::default()
            });
        }

        processes
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Captures an initial snapshot of every existing Thread ID -> Process ID mapping so
/// ETW Hard Pagefault events on pre-existing threads attribute immediately to the right process.
pub fn enumerate_thread_to_pid_map() -> HashMap<u32, u32> {
    let mut map = HashMap::with_capacity(2048);
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        };

        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
                return map;
            };
            let mut entry = THREADENTRY32 {
                dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            if Thread32First(snap, &mut entry).is_ok() {
                loop {
                    map.insert(entry.th32ThreadID, entry.th32OwnerProcessID);
                    if Thread32Next(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
    }
    map
}

/// Resolves the owning Process ID for a single Thread ID (used as a 1-time cache-miss
/// fallback when an ETW Hard Pagefault arrives before a freshly spawned thread's Thread_Start).
pub fn resolve_pid_from_tid(tid: u32) -> Option<u32> {
    if tid == 0 {
        return None;
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            GetProcessIdOfThread, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
        };

        unsafe {
            let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, tid).ok()?;
            let pid = GetProcessIdOfThread(handle);
            let _ = CloseHandle(handle);
            if pid != 0 { Some(pid) } else { None }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = tid;
        None
    }
}
