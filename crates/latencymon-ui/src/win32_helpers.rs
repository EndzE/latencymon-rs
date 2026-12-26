use std::path::Path;

/// Resolves this process's own top-level visible window `HWND`, never returning a window
/// belonging to another process.
#[cfg(windows)]
fn find_own_window_hwnd() -> Option<windows::Win32::Foundation::HWND> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
    };
    use windows::core::BOOL;

    unsafe {
        let cur_pid = GetCurrentProcessId();

        // Fast path: foreground window belongs to us.
        let fg = GetForegroundWindow();
        if !fg.0.is_null() {
            let mut fg_pid = 0u32;
            let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
            if fg_pid == cur_pid {
                return Some(fg);
            }
        }

        // Fallback: enumerate visible top-level windows belonging to this process.
        struct SearchState {
            pid: u32,
            found: HWND,
        }

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let state = unsafe { &mut *(lparam.0 as *mut SearchState) };
            let mut win_pid = 0u32;
            unsafe {
                let _ = GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
                if win_pid == state.pid && IsWindowVisible(hwnd).as_bool() {
                    state.found = hwnd;
                    return BOOL(0); // stop enumeration
                }
            }
            BOOL(1)
        }

        let mut state = SearchState {
            pid: cur_pid,
            found: HWND(std::ptr::null_mut()),
        };
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut state as *mut SearchState) as isize),
        );
        if !state.found.0.is_null() {
            Some(state.found)
        } else {
            None
        }
    }
}

/// Opens Windows File Explorer with the target file selected.
/// Uses `SHOpenFolderAndSelectItems` (safe for paths containing commas/special characters)
/// with a fallback to `explorer.exe /select,...`.
pub fn open_in_explorer(path: &str) {
    if path.trim().is_empty() {
        return;
    }
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::process::CommandExt;
        use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
        use windows::core::PCWSTR;

        let normalized = latencymon_sysinfo::normalize_nt_path(path);
        let wide: Vec<u16> = OsStr::new(&normalized).encode_wide().chain([0]).collect();

        let opened_via_shell = unsafe {
            let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
            if !pidl.is_null() {
                let ok = SHOpenFolderAndSelectItems(pidl, None, 0).is_ok();
                ILFree(Some(pidl));
                ok
            } else {
                false
            }
        };

        if !opened_via_shell {
            let sanitized = normalized.replace('"', "");
            let _ = std::process::Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{sanitized}\""))
                .spawn();
        }
    }
}

/// Opens the native Windows File Properties dialog for the given driver or executable path.
pub fn show_file_properties(path: &str) {
    if path.trim().is_empty() {
        return;
    }
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::Shell::{SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, ShellExecuteExW};
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOW;
        use windows::core::PCWSTR;

        let normalized = latencymon_sysinfo::normalize_nt_path(path);
        if !Path::new(&normalized).exists() {
            return;
        }
        let verb: Vec<u16> = OsStr::new("properties").encode_wide().chain([0]).collect();
        let file: Vec<u16> = OsStr::new(&normalized).encode_wide().chain([0]).collect();
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(file.as_ptr()),
            nShow: SW_SHOW.0,
            ..Default::default()
        };
        unsafe {
            let _ = ShellExecuteExW(&mut info);
        }
    }
}

/// Toggles native Win32 Always-On-Top on this process's own window.
pub fn set_active_window_topmost(topmost: bool) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        };
        if let Some(hwnd) = find_own_window_hwnd() {
            unsafe {
                let insert_after = if topmost {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                };
                let _ = SetWindowPos(
                    hwnd,
                    Some(insert_after),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = topmost;
    }
}

/// Captures this process's own window into a standard 32-bit bottom-up `CF_DIB` bitmap
/// and places it on the Windows clipboard.
pub fn copy_window_screenshot_to_clipboard() -> Result<(i32, i32), String> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{GlobalFree, HANDLE, RECT};
        use windows::Win32::Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, GetWindowDC, ReleaseDC, SRCCOPY, SelectObject,
        };
        use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
        use windows::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows::Win32::System::Memory::{
            GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
        };
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, PW_RENDERFULLCONTENT};

        const CF_DIB_FMT: u32 = 8;

        let Some(hwnd) = find_own_window_hwnd() else {
            return Err("Could not locate LatencyMon-RS window to capture.".into());
        };

        unsafe {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return Err("GetWindowRect failed.".into());
            }
            let width = (rect.right - rect.left).max(0);
            let height = (rect.bottom - rect.top).max(0);
            if width <= 0 || height <= 0 {
                return Err("Window has zero dimensions.".into());
            }

            let win_dc = GetWindowDC(Some(hwnd));
            if win_dc.0.is_null() {
                return Err("GetWindowDC failed.".into());
            }
            let mem_dc = CreateCompatibleDC(Some(win_dc));
            if mem_dc.0.is_null() {
                ReleaseDC(Some(hwnd), win_dc);
                return Err("CreateCompatibleDC failed.".into());
            }

            // Positive biHeight produces a standard bottom-up CF_DIB expected by all Win32 apps.
            let header = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: (width as u32)
                    .saturating_mul(height as u32)
                    .saturating_mul(4),
                ..Default::default()
            };
            let bmi = BITMAPINFO {
                bmiHeader: header,
                ..Default::default()
            };

            let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
            let hbm = match CreateDIBSection(
                Some(mem_dc),
                &bmi,
                DIB_RGB_COLORS,
                &mut bits_ptr,
                None,
                0,
            ) {
                Ok(b) if !b.0.is_null() && !bits_ptr.is_null() => b,
                _ => {
                    let _ = DeleteDC(mem_dc);
                    ReleaseDC(Some(hwnd), win_dc);
                    return Err("CreateDIBSection failed.".into());
                }
            };

            let old_obj = SelectObject(mem_dc, hbm.into());
            let printed = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT));
            if !printed.as_bool() {
                let _ = BitBlt(mem_dc, 0, 0, width, height, Some(win_dc), 0, 0, SRCCOPY);
            }

            let header_bytes = std::mem::size_of::<BITMAPINFOHEADER>();
            let pixel_bytes = (width as usize) * (height as usize) * 4;
            let total_bytes = header_bytes + pixel_bytes;

            let hglobal = match GlobalAlloc(GMEM_MOVEABLE, total_bytes) {
                Ok(h) => h,
                Err(e) => {
                    SelectObject(mem_dc, old_obj);
                    let _ = DeleteObject(hbm.into());
                    let _ = DeleteDC(mem_dc);
                    ReleaseDC(Some(hwnd), win_dc);
                    return Err(format!("GlobalAlloc failed: {e}"));
                }
            };

            let dst = GlobalLock(hglobal).cast::<u8>();
            if dst.is_null() {
                let _ = GlobalFree(Some(hglobal));
                SelectObject(mem_dc, old_obj);
                let _ = DeleteObject(hbm.into());
                let _ = DeleteDC(mem_dc);
                ReleaseDC(Some(hwnd), win_dc);
                return Err("GlobalLock failed.".into());
            }

            std::ptr::copy_nonoverlapping(
                (&header as *const BITMAPINFOHEADER).cast::<u8>(),
                dst,
                header_bytes,
            );
            std::ptr::copy_nonoverlapping(
                bits_ptr.cast::<u8>(),
                dst.add(header_bytes),
                pixel_bytes,
            );
            let _ = GlobalUnlock(hglobal);

            // Clean up GDI objects before interacting with clipboard
            SelectObject(mem_dc, old_obj);
            let _ = DeleteObject(hbm.into());
            let _ = DeleteDC(mem_dc);
            ReleaseDC(Some(hwnd), win_dc);

            if OpenClipboard(Some(hwnd)).is_err() {
                let _ = GlobalFree(Some(hglobal));
                return Err("Could not open Windows clipboard.".into());
            }
            let _ = EmptyClipboard();
            let set_res = SetClipboardData(CF_DIB_FMT, Some(HANDLE(hglobal.0)));
            let _ = CloseClipboard();

            if set_res.is_err() {
                let _ = GlobalFree(Some(hglobal));
                return Err("SetClipboardData(CF_DIB) failed.".into());
            }

            Ok((width, height))
        }
    }
    #[cfg(not(windows))]
    {
        Err("Window screenshot capture is only supported on Windows.".into())
    }
}
