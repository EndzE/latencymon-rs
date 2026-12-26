use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use latencymon_core::ThemeKind;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub is_dark: bool,
    pub bg_canvas: Hsla,
    pub bg_titlebar: Hsla,
    pub bg_surface: Hsla,
    pub bg_elevated: Hsla,
    pub bg_track: Hsla,
    pub bg_row_alt: Hsla,
    pub bg_row_hover: Hsla,
    #[allow(dead_code)]
    pub bg_selected: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub good: Hsla,
    pub good_soft: Hsla,
    pub warn: Hsla,
    pub warn_soft: Hsla,
    pub high: Hsla,
    pub crit: Hsla,
    pub crit_soft: Hsla,
}

impl Palette {
    pub fn for_theme(kind: ThemeKind, system_is_dark: bool) -> Self {
        let resolved = match kind {
            ThemeKind::System => {
                if system_is_dark {
                    ThemeKind::Dark
                } else {
                    ThemeKind::Light
                }
            }
            other => other,
        };

        match resolved {
            ThemeKind::Dark | ThemeKind::System => Self::dark(),
            ThemeKind::Sapphire => Self::sapphire(),
            ThemeKind::Light => Self::light(),
        }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
            bg_canvas: rgb(0x0d1016).into(),
            bg_titlebar: rgb(0x11151d).into(),
            bg_surface: rgb(0x141922).into(),
            bg_elevated: rgb(0x1b2230).into(),
            bg_track: rgb(0x0a0d12).into(),
            bg_row_alt: rgb(0x11161f).into(),
            bg_row_hover: rgb(0x1e2636).into(),
            bg_selected: rgba(0x3b82f633).into(),
            border_subtle: rgb(0x232b3a).into(),
            border_strong: rgb(0x334155).into(),
            text_primary: rgb(0xe6edf3).into(),
            text_secondary: rgb(0x94a3b8).into(),
            text_muted: rgb(0x64748b).into(),
            accent: rgb(0x3b82f6).into(),
            accent_soft: rgba(0x3b82f626).into(),
            good: rgb(0x22c55e).into(),
            good_soft: rgba(0x22c55e1f).into(),
            warn: rgb(0xf59e0b).into(),
            warn_soft: rgba(0xf59e0b22).into(),
            high: rgb(0xf97316).into(),
            crit: rgb(0xef4444).into(),
            crit_soft: rgba(0xef444424).into(),
        }
    }

    pub fn sapphire() -> Self {
        Self {
            is_dark: true,
            bg_canvas: rgb(0x0a111c).into(),
            bg_titlebar: rgb(0x0e1828).into(),
            bg_surface: rgb(0x111d30).into(),
            bg_elevated: rgb(0x182942).into(),
            bg_track: rgb(0x070d16).into(),
            bg_row_alt: rgb(0x0f1929).into(),
            bg_row_hover: rgb(0x1c3150).into(),
            bg_selected: rgba(0x38bdf833).into(),
            border_subtle: rgb(0x213552).into(),
            border_strong: rgb(0x304d75).into(),
            text_primary: rgb(0xe4eefc).into(),
            text_secondary: rgb(0x8fa9cc).into(),
            text_muted: rgb(0x5e7a9e).into(),
            accent: rgb(0x38bdf8).into(),
            accent_soft: rgba(0x38bdf826).into(),
            good: rgb(0x22c55e).into(),
            good_soft: rgba(0x22c55e1f).into(),
            warn: rgb(0xf59e0b).into(),
            warn_soft: rgba(0xf59e0b22).into(),
            high: rgb(0xf97316).into(),
            crit: rgb(0xef4444).into(),
            crit_soft: rgba(0xef444424).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,
            bg_canvas: rgb(0xf3f5f9).into(),
            bg_titlebar: rgb(0xe9edf5).into(),
            bg_surface: rgb(0xffffff).into(),
            bg_elevated: rgb(0xf8fafc).into(),
            bg_track: rgb(0xe2e8f0).into(),
            bg_row_alt: rgb(0xf8fafc).into(),
            bg_row_hover: rgb(0xeef2f7).into(),
            bg_selected: rgba(0x2563eb24).into(),
            border_subtle: rgb(0xdbe2ec).into(),
            border_strong: rgb(0x94a3b8).into(),
            text_primary: rgb(0x0f172a).into(),
            text_secondary: rgb(0x475569).into(),
            text_muted: rgb(0x64748b).into(),
            accent: rgb(0x2563eb).into(),
            accent_soft: rgba(0x2563eb1c).into(),
            good: rgb(0x16a34a).into(),
            good_soft: rgba(0x16a34a1a).into(),
            warn: rgb(0xd97706).into(),
            warn_soft: rgba(0xd977061a).into(),
            high: rgb(0xea580c).into(),
            crit: rgb(0xdc2626).into(),
            crit_soft: rgba(0xdc26261a).into(),
        }
    }

    pub fn severity_color(&self, us: f64, warn_us: f64, high_us: f64, crit_us: f64) -> Hsla {
        if us >= crit_us {
            self.crit
        } else if us >= high_us {
            self.high
        } else if us >= warn_us {
            self.warn
        } else {
            self.good
        }
    }
}

pub fn sync_gpui_theme(kind: ThemeKind, window: Option<&mut Window>, cx: &mut App) {
    let prev_font_size = cx.try_global::<Theme>().map(|t| t.font_size);
    let mode = match kind {
        ThemeKind::Dark | ThemeKind::Sapphire => ThemeMode::Dark,
        ThemeKind::Light => ThemeMode::Light,
        ThemeKind::System => {
            if detect_windows_dark_mode() {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            }
        }
    };
    Theme::change(mode, window, cx);
    // Keep scrollbars always visible and preserve active UI scale font_size across theme switches.
    Theme::update(cx, |theme| {
        theme.scrollbar_mode = ScrollbarMode::Always;
        if let Some(fs) = prev_font_size {
            theme.font_size = fs;
        }
    });
}

/// Applies UI scaling by updating `Theme::font_size` (which `gpui_component::Root::prepare`
/// syncs to `window.set_rem_size` on every frame) and immediately refreshing the window.
pub fn apply_theme_ui_scale(scale_percent: u16, window: &mut Window, cx: &mut App) {
    let base = (16.0 * (scale_percent.clamp(60, 150) as f32 / 100.0)).clamp(9.6, 24.0);
    Theme::update(cx, |theme| {
        theme.font_size = px(base);
    });
    window.set_rem_size(px(base));
    window.refresh();
}

pub fn detect_windows_dark_mode() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
            RegQueryValueExW,
        };
        use windows::core::PCWSTR;

        let subkey: Vec<u16> = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\0"
            .encode_utf16()
            .collect();
        let value_name: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();

        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
            .is_ok()
            {
                let mut val = 0u32;
                let mut len = 4u32;
                let mut ty = REG_VALUE_TYPE::default();
                let ok = RegQueryValueExW(
                    hkey,
                    PCWSTR(value_name.as_ptr()),
                    None,
                    Some(&mut ty),
                    Some((&mut val as *mut u32).cast::<u8>()),
                    Some(&mut len),
                )
                .is_ok();
                let _ = RegCloseKey(hkey);
                if ok {
                    return val == 0;
                }
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        true
    }
}
