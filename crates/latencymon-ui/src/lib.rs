mod icons;
mod session;
mod shell;
mod theme;
mod widgets;
mod win32_helpers;

use crate::shell::{
    CloseOverlay, CopyReport, CopyScreenshot, LatencyMonShell, OpenHelp, OpenOptions, StartMonitor,
    StopMonitor,
};
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use latencymon_core::{AppConfig, PortablePaths, SessionSnapshot};

pub fn run_app(paths: PortablePaths, config: AppConfig) {
    let sys_info = latencymon_sysinfo::collect_basic_system_info();
    let cpus = latencymon_sysinfo::initial_cpu_rows(
        sys_info.logical_cpus,
        &config.cpus.excluded_cpus,
    );
    let is_elevated = latencymon_sysinfo::is_process_elevated();

    let mut initial_snapshot = SessionSnapshot::default();
    initial_snapshot.system_info = sys_info;
    initial_snapshot.cpus = cpus;
    initial_snapshot.is_elevated = is_elevated;
    initial_snapshot.measuring_method = config.general.measuring_method;
    initial_snapshot.etw_stats.configured_buffer_size_kb = config.etw.buffer_size_kb;
    initial_snapshot.etw_stats.configured_min_buffers = config.etw.min_buffers;
    initial_snapshot.etw_stats.configured_max_buffers = config.etw.max_buffers;

    let win_w = config.appearance.window_width.clamp(900.0, 2560.0);
    let win_h = config.appearance.window_height.clamp(620.0, 1600.0);

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::sync_gpui_theme(config.appearance.theme, None, cx);

            cx.bind_keys([
                KeyBinding::new("ctrl-m", StartMonitor, Some("LatencyMonShell")),
                KeyBinding::new("ctrl-s", StopMonitor, Some("LatencyMonShell")),
                KeyBinding::new("ctrl-,", OpenOptions, Some("LatencyMonShell")),
                KeyBinding::new("f1", OpenHelp, Some("LatencyMonShell")),
                KeyBinding::new("escape", CloseOverlay, Some("LatencyMonShell")),
                KeyBinding::new("ctrl-shift-c", CopyReport, Some("LatencyMonShell")),
                KeyBinding::new("ctrl-shift-s", CopyScreenshot, Some("LatencyMonShell")),
            ]);

            let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
            let initial_bounds = if config.appearance.window_maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            };
            let mut titlebar = TitleBar::title_bar_options();
            titlebar.title = Some("LatencyMon-RS".into());
            let options = WindowOptions {
                window_bounds: Some(initial_bounds),
                window_min_size: Some(size(px(900.0), px(620.0))),
                titlebar: Some(titlebar),
                ..TitleBar::window_options()
            };

            let paths = paths.clone();
            let config = config.clone();
            let snap = initial_snapshot.clone();

            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| LatencyMonShell::new(paths, config, snap, window, cx))
            })
            .expect("failed to open LatencyMon-RS main window");
        });
}
