use gpui_kit::RenderImage;
use image::{Frame, RgbaImage};
use smallvec::smallvec;
use std::collections::HashMap;
use std::sync::Arc;

/// Builds a map of lowercased executable path -> cached 16x16 native Windows shell icon (`RenderImage`).
/// Intended to run on a background thread so UI frames never stall on Win32 shell/GDI queries.
pub fn extract_process_icons(paths: &[String]) -> HashMap<String, Arc<RenderImage>> {
    #[cfg(windows)]
    let com_initialized = unsafe {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok()
    };

    let mut out = HashMap::new();
    for path in paths {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed.to_ascii_lowercase();
        if out.contains_key(&key) {
            continue;
        }
        if let Some(img) = extract_small_icon_render_image(trimmed) {
            out.insert(key, img);
        }
    }

    #[cfg(windows)]
    if com_initialized {
        unsafe {
            windows::Win32::System::Com::CoUninitialize();
        }
    }

    out
}

#[cfg(windows)]
fn extract_small_icon_render_image(path: &str) -> Option<Arc<RenderImage>> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
        GetDIBits, GetObjectW, ReleaseDC,
    };
    use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_SMALLICON, SHGetFileInfoW};
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};
    use windows::core::PCWSTR;

    let wide: Vec<u16> = OsStr::new(path).encode_wide().chain([0]).collect();

    unsafe {
        let mut shfi = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_SMALLICON,
        );
        if ok == 0 || shfi.hIcon.0.is_null() {
            return None;
        }

        let result = hicon_to_render_image(shfi.hIcon);
        let _ = DestroyIcon(shfi.hIcon);
        return result;
    }

    unsafe fn hicon_to_render_image(
        hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
    ) -> Option<Arc<RenderImage>> {
        let mut icon_info = ICONINFO::default();
        if unsafe { GetIconInfo(hicon, &mut icon_info) }.is_err() {
            return None;
        }

        let mut render_img = None;
        let hdc = unsafe { GetDC(None) };

        if !hdc.0.is_null() && !icon_info.hbmColor.0.is_null() {
            let mut bm = BITMAP::default();
            let got = unsafe {
                GetObjectW(
                    icon_info.hbmColor.into(),
                    std::mem::size_of::<BITMAP>() as i32,
                    Some((&mut bm as *mut BITMAP).cast::<core::ffi::c_void>()),
                )
            };
            if got > 0
                && bm.bmWidth > 0
                && bm.bmHeight > 0
                && bm.bmWidth <= 128
                && bm.bmHeight <= 128
            {
                let w = bm.bmWidth as u32;
                let h = bm.bmHeight as u32;
                let mut bi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w as i32,
                        biHeight: -(h as i32), // top-down DIB
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };

                // GPUI RenderImage expects BGRA pixel layout directly (exact native Win32 DIB order).
                let mut bgra = vec![0u8; (w * h * 4) as usize];
                let lines = unsafe {
                    GetDIBits(
                        hdc,
                        icon_info.hbmColor,
                        0,
                        h,
                        Some(bgra.as_mut_ptr().cast::<core::ffi::c_void>()),
                        &mut bi,
                        DIB_RGB_COLORS,
                    )
                };

                if lines > 0 {
                    // If legacy icon has all-zero alpha channel, reconstruct alpha from hbmMask.
                    let (px_chunks, _) = bgra.as_chunks::<4>();
                    let has_alpha = px_chunks.iter().any(|px| px[3] != 0);
                    if !has_alpha && !icon_info.hbmMask.0.is_null() {
                        let mut mask_bgra = vec![0u8; (w * h * 4) as usize];
                        let mask_lines = unsafe {
                            GetDIBits(
                                hdc,
                                icon_info.hbmMask,
                                0,
                                h,
                                Some(mask_bgra.as_mut_ptr().cast::<core::ffi::c_void>()),
                                &mut bi,
                                DIB_RGB_COLORS,
                            )
                        };
                        let (dst_chunks, _) = bgra.as_chunks_mut::<4>();
                        if mask_lines > 0 {
                            let (mask_chunks, _) = mask_bgra.as_chunks::<4>();
                            for (dst, m) in dst_chunks.iter_mut().zip(mask_chunks.iter()) {
                                // Mask pixel 0 = opaque, non-zero = transparent
                                dst[3] = if m[0] == 0 { 255 } else { 0 };
                            }
                        } else {
                            for dst in dst_chunks {
                                dst[3] = 255;
                            }
                        }
                    }

                    if let Some(buf) = RgbaImage::from_raw(w, h, bgra) {
                        render_img = Some(Arc::new(RenderImage::new(smallvec![Frame::new(buf)])));
                    }
                }
            }
        }

        if !hdc.0.is_null() {
            unsafe {
                ReleaseDC(None, hdc);
            }
        }
        if !icon_info.hbmColor.0.is_null() {
            unsafe {
                let _ = DeleteObject(icon_info.hbmColor.into());
            }
        }
        if !icon_info.hbmMask.0.is_null() {
            unsafe {
                let _ = DeleteObject(icon_info.hbmMask.into());
            }
        }
        render_img
    }
}

#[cfg(not(windows))]
fn extract_small_icon_render_image(_path: &str) -> Option<Arc<RenderImage>> {
    None
}
