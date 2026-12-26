mod components;
mod modals;
mod tabs;

use crate::icons::extract_process_icons;
use crate::session::LiveMonitorSession;
use crate::theme::{Palette, apply_theme_ui_scale, detect_windows_dark_mode, sync_gpui_theme};
use crate::win32_helpers::{copy_window_screenshot_to_clipboard, set_active_window_topmost};
use components::{menu_divider, menu_section_label, sp};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use latencymon_core::report::{
    export_cpus_csv, export_drivers_csv, export_monitor_csv, export_processes_csv,
    format_duration_hms, render_stats_report,
};
use latencymon_core::{
    AppConfig, CpuRow, DisplayFilter, DriverRow, MonitorEvent, PortablePaths, ProcessRow,
    SessionSnapshot, SessionState, TimelinePoint,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

actions!(
    latencymon,
    [
        StartMonitor,
        StopMonitor,
        OpenOptions,
        OpenHelp,
        CloseOverlay,
        CopyReport,
        CopyScreenshot
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Main,
    Stats,
    Processes,
    Drivers,
    Cpus,
    Monitor,
}

impl ActiveTab {
    const ALL: &'static [ActiveTab] = &[
        ActiveTab::Main,
        ActiveTab::Stats,
        ActiveTab::Processes,
        ActiveTab::Drivers,
        ActiveTab::Cpus,
        ActiveTab::Monitor,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Main => "Main",
            Self::Stats => "Stats",
            Self::Processes => "Processes",
            Self::Drivers => "Drivers",
            Self::Cpus => "CPUs",
            Self::Monitor => "Monitor",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionsTab {
    Appearance,
    General,
    Etw,
    Cpus,
    Monitor,
}

impl OptionsTab {
    const ALL: &'static [OptionsTab] = &[
        OptionsTab::Appearance,
        OptionsTab::General,
        OptionsTab::Etw,
        OptionsTab::Cpus,
        OptionsTab::Monitor,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::General => "General",
            Self::Etw => "ETW",
            Self::Cpus => "CPUs",
            Self::Monitor => "Monitor",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveModal {
    None,
    Options(OptionsTab),
    DisplayFilter,
    InDepthTestsPlaceholder,
    Help,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverSortCol {
    File,
    IsrCount,
    DpcCount,
    HighestExec,
    TotalExec,
    Company,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessSortCol {
    Name,
    Pid,
    HardPagefaults,
    HighestRes,
    TotalRes,
    Company,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuSortCol {
    Index,
    Monitored,
    IsrCount,
    HighestIsr,
    DpcCount,
    HighestDpc,
    TotalExec,
    InterruptPct,
}

#[derive(Debug, Clone)]
pub(super) struct RowContextMenu {
    pub(super) position: Point<Pixels>,
    pub(super) label: String,
    pub(super) file_path: String,
    pub(super) copy_line: String,
}

struct CachedIndices<K: PartialEq> {
    key: Option<K>,
    indices: Arc<Vec<usize>>,
}

impl<K: PartialEq> Default for CachedIndices<K> {
    fn default() -> Self {
        Self {
            key: None,
            indices: Arc::new(Vec::new()),
        }
    }
}

type DriverCacheKey = (usize, DisplayFilter, String, (DriverSortCol, bool));
type ProcessCacheKey = (usize, DisplayFilter, String, (ProcessSortCol, bool));
type MonitorCacheKey = (usize, DisplayFilter, String);

enum ExportPayload {
    StatsText(String),
    Drivers(Vec<DriverRow>),
    Processes(Vec<ProcessRow>),
    Cpus(Vec<CpuRow>),
    Monitor(Vec<Arc<MonitorEvent>>),
}

pub struct LatencyMonShell {
    pub(super) paths: PortablePaths,
    pub(super) config: AppConfig,
    pub(super) draft_config: AppConfig,
    pub(super) snapshot: Arc<SessionSnapshot>,
    pub(super) process_icons: Arc<HashMap<String, Arc<RenderImage>>>,
    pub(super) active_tab: ActiveTab,
    pub(super) active_modal: ActiveModal,
    pub(super) app_menu_open: bool,
    pub(super) row_menu: Option<RowContextMenu>,
    pub(super) toast_message: Option<String>,
    pub(super) loading_inventory: bool,
    pub(super) live_session: Option<LiveMonitorSession>,
    starting_session: bool,
    poll_generation: u64,
    pub(super) timeline_paused: bool,
    pub(super) paused_timeline: Option<Vec<TimelinePoint>>,
    pub(super) timeline_hover_ratio: Option<f32>,
    pub(super) timeline_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,

    // Table sorting & filtered/sorted index caches
    pub(super) driver_sort: (DriverSortCol, bool),
    pub(super) process_sort: (ProcessSortCol, bool),
    pub(super) cpu_sort: (CpuSortCol, bool),
    drivers_cache: CachedIndices<DriverCacheKey>,
    processes_cache: CachedIndices<ProcessCacheKey>,
    monitor_cache: CachedIndices<MonitorCacheKey>,

    // Always-visible draggable scroll handles
    pub(super) main_scroll: ScrollHandle,
    pub(super) stats_scroll: ScrollHandle,
    pub(super) drivers_scroll: UniformListScrollHandle,
    pub(super) processes_scroll: UniformListScrollHandle,
    pub(super) cpus_scroll: ScrollHandle,
    pub(super) monitor_scroll: UniformListScrollHandle,
    pub(super) options_scroll: ScrollHandle,

    // Live interactive search, Display Filter inputs, and UI Scaling slider
    pub(super) search_input: Entity<InputState>,
    pub(super) filter_include_input: Entity<InputState>,
    pub(super) filter_exclude_input: Entity<InputState>,
    pub(super) scale_slider: Entity<SliderState>,
    _subscriptions: Vec<Subscription>,

    focus_handle: FocusHandle,
}

impl LatencyMonShell {
    pub fn new(
        paths: PortablePaths,
        config: AppConfig,
        initial_snapshot: SessionSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        sync_gpui_theme(config.appearance.theme, Some(window), cx);
        Self::apply_ui_scale(config.appearance.ui_scale_percent, window, cx);

        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Quick filter by name, path, company...")
        });
        let filter_include_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("e.g. nvlddmkm, dxgkrnl (comma-separated)");
            st.set_value(config.filter.include.clone(), window, cx);
            st
        });
        let filter_exclude_input = cx.new(|cx| {
            let mut st =
                InputState::new(window, cx).placeholder("e.g. system, idle (comma-separated)");
            st.set_value(config.filter.exclude.clone(), window, cx);
            st
        });

        let scale_slider = cx.new(|_| {
            SliderState::new()
                .min(60.0)
                .max(150.0)
                .step(5.0)
                .default_value(config.appearance.ui_scale_percent as f32)
        });

        let sub_search = cx.subscribe(&search_input, |_this, _entity, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub_scale = cx.subscribe_in(
            &scale_slider,
            window,
            |this, _entity, event: &SliderEvent, window, cx| {
                let val = match *event {
                    SliderEvent::Change(v) | SliderEvent::Release(v) => v,
                };
                let pct = (val.start().round() as u16).clamp(60, 150);
                if this.draft_config.appearance.ui_scale_percent != pct {
                    this.draft_config.appearance.ui_scale_percent = pct;
                    Self::apply_ui_scale(pct, window, cx);
                    cx.notify();
                }
            },
        );

        let draft_config = config.clone();
        let start_paused = !config.general.auto_start_live_timeline;
        let initial_topmost = config.appearance.stay_on_top;
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let mut shell = Self {
            paths,
            config,
            draft_config,
            snapshot: Arc::new(initial_snapshot),
            process_icons: Arc::new(HashMap::new()),
            active_tab: ActiveTab::Main,
            active_modal: ActiveModal::None,
            app_menu_open: false,
            row_menu: None,
            toast_message: Some("Loading Windows system, driver & process inventory...".into()),
            loading_inventory: true,
            live_session: None,
            starting_session: false,
            poll_generation: 0,
            timeline_paused: start_paused,
            paused_timeline: if start_paused { Some(Vec::new()) } else { None },
            timeline_hover_ratio: None,
            timeline_bounds: Rc::new(Cell::new(None)),
            driver_sort: (DriverSortCol::HighestExec, true),
            process_sort: (ProcessSortCol::HardPagefaults, true),
            cpu_sort: (CpuSortCol::Index, false),
            drivers_cache: CachedIndices::default(),
            processes_cache: CachedIndices::default(),
            monitor_cache: CachedIndices::default(),
            main_scroll: ScrollHandle::new(),
            stats_scroll: ScrollHandle::new(),
            drivers_scroll: UniformListScrollHandle::new(),
            processes_scroll: UniformListScrollHandle::new(),
            cpus_scroll: ScrollHandle::new(),
            monitor_scroll: UniformListScrollHandle::new(),
            options_scroll: ScrollHandle::new(),
            search_input,
            filter_include_input,
            filter_exclude_input,
            scale_slider,
            _subscriptions: vec![sub_search, sub_scale],
            focus_handle,
        };

        let weak_self = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            if let Some(ent) = weak_self.upgrade() {
                ent.update(cx, |this, _cx| {
                    this.persist_window_state_and_stop(window);
                });
            }
            true
        });

        if initial_topmost {
            cx.spawn(async move |_this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                set_active_window_topmost(true);
            })
            .detach();
        }

        shell.spawn_inventory_refresh(true, cx);
        shell
    }

    fn persist_window_state_and_stop(&mut self, window: &Window) {
        if let Some(session) = self.live_session.take() {
            let _ = session.stop();
        }
        let maximized = window.is_maximized();
        let bounds = match window.window_bounds() {
            WindowBounds::Windowed(b) | WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => {
                b
            }
        };
        let w = f32::from(bounds.size.width).clamp(900.0, 3840.0);
        let h = f32::from(bounds.size.height).clamp(620.0, 2160.0);
        let changed = (self.config.appearance.window_width - w).abs() > 1.0
            || (self.config.appearance.window_height - h).abs() > 1.0
            || self.config.appearance.window_maximized != maximized;
        if changed || self.paths.config_file().exists() {
            self.config.appearance.window_width = w;
            self.config.appearance.window_height = h;
            self.config.appearance.window_maximized = maximized;
            let _ = self.config.save(&self.paths);
        }
    }

    fn copy_screenshot_to_clipboard(&mut self, cx: &mut Context<Self>) {
        // Dismiss overlays first so the dropdown does not cover the captured screenshot.
        self.app_menu_open = false;
        self.row_menu = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(90))
                .await;
            let res = copy_window_screenshot_to_clipboard();
            let _ = this.update(cx, |this, cx| {
                this.toast_message = Some(match res {
                    Ok((w, h)) => format!("Window screenshot ({w}×{h}) copied to clipboard."),
                    Err(e) => format!("Screenshot failed: {e}"),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn spawn_inventory_refresh(
        &mut self,
        initial_startup: bool,
        cx: &mut Context<Self>,
    ) {
        if !initial_startup && (self.live_session.is_some() || self.starting_session) {
            self.toast_message = Some(
                "Stop monitoring before manually refreshing the driver & process inventory.".into(),
            );
            cx.notify();
            return;
        }

        self.loading_inventory = true;
        let excluded = self.config.cpus.excluded_cpus.clone();
        let retrieve_lists = if initial_startup {
            self.config.general.retrieve_info_at_startup
        } else {
            true
        };

        cx.spawn(async move |this, cx| {
            let (inv, icons) = cx
                .background_executor()
                .spawn(async move {
                    let inv =
                        latencymon_sysinfo::collect_startup_inventory(&excluded, retrieve_lists);
                    let icons = if retrieve_lists {
                        let paths: Vec<String> = inv
                            .processes
                            .iter()
                            .filter(|p| !p.full_path.is_empty())
                            .map(|p| p.full_path.clone())
                            .collect();
                        extract_process_icons(&paths)
                    } else {
                        HashMap::new()
                    };
                    (inv, icons)
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.loading_inventory = false;
                // Do not clobber an active live session if the user started one while inventory ran.
                if this.live_session.is_some() || this.starting_session {
                    if !icons.is_empty() {
                        let mut merged = (*this.process_icons).clone();
                        merged.extend(icons);
                        this.process_icons = Arc::new(merged);
                    }
                    cx.notify();
                    return;
                }

                let drv_count = inv.drivers.len();
                let proc_count = inv.processes.len();
                let mut snap = (*this.snapshot).clone();
                snap.system_info = inv.system_info;
                snap.cpu_speed = inv.cpu_speed;
                snap.cpus = inv.cpus;
                if retrieve_lists {
                    snap.drivers = inv.drivers;
                    snap.processes = inv.processes;
                    this.process_icons = Arc::new(icons);
                }
                this.snapshot = Arc::new(snap);
                this.toast_message = Some(if retrieve_lists {
                    format!(
                        "Inventory ready — {drv_count} kernel drivers, {proc_count} processes."
                    )
                } else {
                    "System information ready (startup driver/process scan disabled in Options)."
                        .into()
                });
                if initial_startup
                    && this.config.general.auto_start_analysis
                    && this.snapshot.is_elevated
                    && this.live_session.is_none()
                    && !this.starting_session
                {
                    this.start_monitoring(cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn spawn_missing_icons_refresh(&self, cx: &mut Context<Self>) {
        let missing_paths: Vec<String> = self
            .snapshot
            .processes
            .iter()
            .filter(|p| {
                !p.full_path.is_empty()
                    && !self
                        .process_icons
                        .contains_key(&p.full_path.to_ascii_lowercase())
            })
            .map(|p| p.full_path.clone())
            .collect();

        if missing_paths.is_empty() {
            return;
        }

        cx.spawn(async move |this, cx| {
            let new_icons = cx
                .background_executor()
                .spawn(async move { extract_process_icons(&missing_paths) })
                .await;
            if new_icons.is_empty() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let mut merged = (*this.process_icons).clone();
                merged.extend(new_icons);
                this.process_icons = Arc::new(merged);
                cx.notify();
            });
        })
        .detach();
    }

    fn palette(&self) -> Palette {
        Palette::for_theme(self.config.appearance.theme, detect_windows_dark_mode())
    }

    pub(super) fn apply_ui_scale(scale_percent: u16, window: &mut Window, cx: &mut App) {
        apply_theme_ui_scale(scale_percent, window, cx);
    }

    pub(super) fn save_config(&mut self) {
        if let Err(err) = self.config.save(&self.paths) {
            self.toast_message = Some(format!("Failed to save config: {err}"));
        }
    }

    fn start_monitoring(&mut self, cx: &mut Context<Self>) {
        self.app_menu_open = false;
        if self.starting_session || self.live_session.is_some() {
            return;
        }
        if self.config.general.auto_sort_drivers {
            self.driver_sort = (DriverSortCol::HighestExec, true);
        }
        if self.config.general.auto_sort_processes {
            self.process_sort = (ProcessSortCol::HardPagefaults, true);
        }
        if self.config.general.auto_start_live_timeline {
            self.timeline_paused = false;
            self.paused_timeline = None;
        } else {
            self.timeline_paused = true;
            self.paused_timeline = Some(Vec::new());
        }

        self.starting_session = true;
        self.toast_message = Some("Starting Windows ETW Private System Logger...".into());
        cx.notify();

        let cfg = self.config.clone();
        let is_elevated = self.snapshot.is_elevated;
        let sys_info = self.snapshot.system_info.clone();
        let cpu_speed = self.snapshot.cpu_speed.clone();
        let cpus = self.snapshot.cpus.clone();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    LiveMonitorSession::start(cfg, is_elevated, sys_info, cpu_speed, cpus)
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.starting_session = false;
                match result {
                    Ok(session) => {
                        this.snapshot = session.latest_snapshot();
                        this.live_session = Some(session);
                        this.spawn_missing_icons_refresh(cx);
                        this.toast_message =
                            Some("Live ETW kernel tracing + High-Res Latency Probe active.".into());
                        this.poll_generation = this.poll_generation.wrapping_add(1);
                        let poll_gen = this.poll_generation;
                        this.spawn_snapshot_poller(poll_gen, cx);
                    }
                    Err(err) => {
                        this.toast_message = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn spawn_snapshot_poller(&self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.poll_generation != generation {
                            return false;
                        }
                        if let Some(session) = &this.live_session {
                            let snap = session.latest_snapshot();
                            let lost_stop = snap.state == SessionState::StoppedBuffersLost;
                            this.snapshot = snap;
                            if lost_stop {
                                this.live_session = None;
                                this.toast_message = Some(
                                    "Monitor stopped automatically: ETW event buffers were lost."
                                        .into(),
                                );
                                cx.notify();
                                return false;
                            }
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn stop_monitoring(&mut self, cx: &mut Context<Self>) {
        self.app_menu_open = false;
        self.poll_generation = self.poll_generation.wrapping_add(1);
        let Some(session) = self.live_session.take() else {
            return;
        };
        self.toast_message = Some("Stopping ETW kernel session and flushing buffers...".into());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let final_snap = cx
                .background_executor()
                .spawn(async move { session.stop() })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.snapshot = final_snap;
                this.toast_message = Some("Monitoring stopped cleanly.".into());
                cx.notify();
            });
        })
        .detach();
    }

    fn cycle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.config.appearance.theme = self.config.appearance.theme.cycle();
        sync_gpui_theme(self.config.appearance.theme, Some(window), cx);
        self.save_config();
        self.toast_message = Some(format!("Theme: {}", self.config.appearance.theme.label()));
        cx.notify();
    }

    fn toggle_stay_on_top(&mut self, cx: &mut Context<Self>) {
        self.config.appearance.stay_on_top = !self.config.appearance.stay_on_top;
        set_active_window_topmost(self.config.appearance.stay_on_top);
        self.save_config();
        self.toast_message = Some(if self.config.appearance.stay_on_top {
            "Window pinned on top.".into()
        } else {
            "Window unpinned.".into()
        });
        cx.notify();
    }

    pub(super) fn copy_report_to_clipboard(&mut self, cx: &mut Context<Self>) {
        let report = render_stats_report(&self.snapshot);
        cx.write_to_clipboard(ClipboardItem::new_string(report));
        self.toast_message = Some("Copied diagnostic report text to clipboard.".into());
        cx.notify();
    }

    pub(super) fn export_active_view(&mut self, cx: &mut Context<Self>) {
        self.app_menu_open = false;
        let default_dir = self
            .paths
            .ensure_exports_dir()
            .unwrap_or_else(|_| self.paths.exports_dir());

        let (default_name, filter_name, ext, payload) = match self.active_tab {
            ActiveTab::Main | ActiveTab::Stats => (
                "latencymon-report.txt",
                "Text Report",
                "txt",
                ExportPayload::StatsText(render_stats_report(&self.snapshot)),
            ),
            ActiveTab::Drivers => {
                let indices = self.cached_driver_indices(cx);
                let rows = indices
                    .iter()
                    .map(|&i| self.snapshot.drivers[i].clone())
                    .collect();
                (
                    "latencymon-drivers.csv",
                    "CSV Table",
                    "csv",
                    ExportPayload::Drivers(rows),
                )
            }
            ActiveTab::Processes => {
                let indices = self.cached_process_indices(cx);
                let rows = indices
                    .iter()
                    .map(|&i| self.snapshot.processes[i].clone())
                    .collect();
                (
                    "latencymon-processes.csv",
                    "CSV Table",
                    "csv",
                    ExportPayload::Processes(rows),
                )
            }
            ActiveTab::Cpus => (
                "latencymon-cpus.csv",
                "CSV Table",
                "csv",
                ExportPayload::Cpus(self.sorted_cpus()),
            ),
            ActiveTab::Monitor => {
                let indices = self.cached_monitor_indices(cx);
                let events = indices
                    .iter()
                    .map(|&i| self.snapshot.monitor_events[i].clone())
                    .collect();
                (
                    "latencymon-monitor.csv",
                    "CSV Table",
                    "csv",
                    ExportPayload::Monitor(events),
                )
            }
        };

        cx.spawn(async move |this, cx| {
            let picked = rfd::AsyncFileDialog::new()
                .set_directory(&default_dir)
                .set_file_name(default_name)
                .add_filter(filter_name, &[ext])
                .save_file()
                .await;

            let Some(file_handle) = picked else {
                return;
            };
            let path = file_handle.path().to_path_buf();
            let path_for_write = path.clone();

            let res: Result<(), String> = cx
                .background_executor()
                .spawn(async move {
                    let out = match payload {
                        ExportPayload::StatsText(text) => {
                            std::fs::write(&path_for_write, text).map_err(Into::into)
                        }
                        ExportPayload::Drivers(rows) => export_drivers_csv(&rows, &path_for_write),
                        ExportPayload::Processes(rows) => {
                            export_processes_csv(&rows, &path_for_write)
                        }
                        ExportPayload::Cpus(rows) => export_cpus_csv(&rows, &path_for_write),
                        ExportPayload::Monitor(events) => {
                            export_monitor_csv(&events, &path_for_write)
                        }
                    };
                    out.map_err(|e| e.to_string())
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.toast_message = Some(match res {
                    Ok(()) => format!("Exported active view to {}", path.display()),
                    Err(e) => format!("Export failed: {e}"),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn open_options(&mut self, tab: OptionsTab, window: &mut Window, cx: &mut Context<Self>) {
        self.app_menu_open = false;
        self.row_menu = None;
        self.draft_config = self.config.clone();
        let cur_scale = self.config.appearance.ui_scale_percent as f32;
        self.scale_slider.update(cx, |st, cx| {
            st.set_value(cur_scale, window, cx);
        });
        self.active_modal = ActiveModal::Options(tab);
        cx.notify();
    }

    pub(super) fn cancel_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Restore committed UI scale if the user live-previewed another scale before cancelling.
        Self::apply_ui_scale(self.config.appearance.ui_scale_percent, window, cx);
        let committed_scale = self.config.appearance.ui_scale_percent as f32;
        self.scale_slider.update(cx, |st, cx| {
            st.set_value(committed_scale, window, cx);
        });
        self.active_modal = ActiveModal::None;
        cx.notify();
    }

    pub(super) fn open_display_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.app_menu_open = false;
        self.row_menu = None;
        let inc = self.config.filter.include.clone();
        let exc = self.config.filter.exclude.clone();
        self.filter_include_input
            .update(cx, |st, cx| st.set_value(inc, window, cx));
        self.filter_exclude_input
            .update(cx, |st, cx| st.set_value(exc, window, cx));
        self.active_modal = ActiveModal::DisplayFilter;
        cx.notify();
    }

    pub(super) fn apply_draft_options(
        &mut self,
        close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.draft_config.sanitize();
        let startup_info_changed = self.draft_config.general.retrieve_info_at_startup
            && !self.config.general.retrieve_info_at_startup;
        self.config = self.draft_config.clone();
        sync_gpui_theme(self.config.appearance.theme, Some(window), cx);
        Self::apply_ui_scale(self.config.appearance.ui_scale_percent, window, cx);
        set_active_window_topmost(self.config.appearance.stay_on_top);

        let mut snap = (*self.snapshot).clone();
        for cpu in &mut snap.cpus {
            cpu.monitored = self.config.cpus.is_monitored(cpu.cpu_index);
        }
        snap.measuring_method = self.config.general.measuring_method;
        self.snapshot = Arc::new(snap);

        self.save_config();
        if let Some(session) = &self.live_session {
            session.update_monitor_config(self.config.monitor.clone());
        }
        if startup_info_changed && self.live_session.is_none() {
            self.spawn_inventory_refresh(false, cx);
        }
        if close {
            self.active_modal = ActiveModal::None;
        }
        self.toast_message = Some("Settings saved to portable data/config.toml.".into());
        cx.notify();
    }

    fn quick_search_query(&self, cx: &App) -> String {
        self.search_input
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase()
    }

    pub(super) fn cached_driver_indices(&mut self, cx: &App) -> Arc<Vec<usize>> {
        let quick = self.quick_search_query(cx);
        let key: DriverCacheKey = (
            Arc::as_ptr(&self.snapshot) as usize,
            self.config.filter.clone(),
            quick.clone(),
            self.driver_sort,
        );
        if self.drivers_cache.key.as_ref() == Some(&key) {
            return self.drivers_cache.indices.clone();
        }

        let compiled = self.config.filter.compile();
        let drivers = &self.snapshot.drivers;
        let mut indices: Vec<usize> = drivers
            .iter()
            .enumerate()
            .filter(|(_, d)| {
                compiled.matches_fields(
                    &[
                        d.file_name.as_str(),
                        d.description.as_str(),
                        d.company.as_str(),
                        d.version.as_str(),
                        d.full_path.as_str(),
                    ],
                    &quick,
                )
            })
            .map(|(i, _)| i)
            .collect();

        let (col, desc) = self.driver_sort;
        indices.sort_by(|&ai, &bi| {
            let a = &drivers[ai];
            let b = &drivers[bi];
            let ord = match col {
                DriverSortCol::File => a
                    .file_name
                    .to_ascii_lowercase()
                    .cmp(&b.file_name.to_ascii_lowercase()),
                DriverSortCol::IsrCount => a.isr_count.cmp(&b.isr_count),
                DriverSortCol::DpcCount => a.dpc_count.cmp(&b.dpc_count),
                DriverSortCol::HighestExec => a
                    .highest_execution_us()
                    .total_cmp(&b.highest_execution_us())
                    .then_with(|| (a.dpc_count + a.isr_count).cmp(&(b.dpc_count + b.isr_count)))
                    .then_with(|| {
                        b.file_name
                            .to_ascii_lowercase()
                            .cmp(&a.file_name.to_ascii_lowercase())
                    }),
                DriverSortCol::TotalExec => a
                    .total_execution_ms()
                    .total_cmp(&b.total_execution_ms()),
                DriverSortCol::Company => a
                    .company
                    .to_ascii_lowercase()
                    .cmp(&b.company.to_ascii_lowercase()),
            };
            if desc { ord.reverse() } else { ord }
        });

        let arc = Arc::new(indices);
        self.drivers_cache.key = Some(key);
        self.drivers_cache.indices = arc.clone();
        arc
    }

    pub(super) fn cached_process_indices(&mut self, cx: &App) -> Arc<Vec<usize>> {
        let quick = self.quick_search_query(cx);
        let key: ProcessCacheKey = (
            Arc::as_ptr(&self.snapshot) as usize,
            self.config.filter.clone(),
            quick.clone(),
            self.process_sort,
        );
        if self.processes_cache.key.as_ref() == Some(&key) {
            return self.processes_cache.indices.clone();
        }

        let compiled = self.config.filter.compile();
        let processes = &self.snapshot.processes;
        let mut pid_buf = String::with_capacity(12);
        let mut indices: Vec<usize> = processes
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                pid_buf.clear();
                use std::fmt::Write as _;
                let _ = write!(pid_buf, "{}", p.pid);
                compiled.matches_fields(
                    &[
                        p.image_name.as_str(),
                        pid_buf.as_str(),
                        p.description.as_str(),
                        p.company.as_str(),
                        p.full_path.as_str(),
                    ],
                    &quick,
                )
            })
            .map(|(i, _)| i)
            .collect();

        let (col, desc) = self.process_sort;
        indices.sort_by(|&ai, &bi| {
            let a = &processes[ai];
            let b = &processes[bi];
            let ord = match col {
                ProcessSortCol::Name => a
                    .image_name
                    .to_ascii_lowercase()
                    .cmp(&b.image_name.to_ascii_lowercase()),
                ProcessSortCol::Pid => a.pid.cmp(&b.pid),
                ProcessSortCol::HardPagefaults => a.hard_pagefaults.cmp(&b.hard_pagefaults).then_with(
                    || {
                        a.image_name
                            .to_ascii_lowercase()
                            .cmp(&b.image_name.to_ascii_lowercase())
                    },
                ),
                ProcessSortCol::HighestRes => a
                    .highest_resolution_us
                    .total_cmp(&b.highest_resolution_us),
                ProcessSortCol::TotalRes => a
                    .total_resolution_ms()
                    .total_cmp(&b.total_resolution_ms()),
                ProcessSortCol::Company => a
                    .company
                    .to_ascii_lowercase()
                    .cmp(&b.company.to_ascii_lowercase()),
            };
            if desc { ord.reverse() } else { ord }
        });

        let arc = Arc::new(indices);
        self.processes_cache.key = Some(key);
        self.processes_cache.indices = arc.clone();
        arc
    }

    pub(super) fn cached_monitor_indices(&mut self, cx: &App) -> Arc<Vec<usize>> {
        let quick = self.quick_search_query(cx);
        let key: MonitorCacheKey = (
            Arc::as_ptr(&self.snapshot.monitor_events) as usize,
            self.config.filter.clone(),
            quick.clone(),
        );
        if self.monitor_cache.key.as_ref() == Some(&key) {
            return self.monitor_cache.indices.clone();
        }

        let events = &self.snapshot.monitor_events;
        let compiled = self.config.filter.compile();
        let indices: Vec<usize> = if !compiled.is_active() && quick.is_empty() {
            (0..events.len()).collect()
        } else {
            let mut cpu_buf = String::with_capacity(8);
            events
                .iter()
                .enumerate()
                .filter(|(_, ev)| {
                    cpu_buf.clear();
                    use std::fmt::Write as _;
                    let _ = write!(cpu_buf, "{}", ev.cpu_index);
                    compiled.matches_fields(
                        &[
                            ev.kind.label(),
                            cpu_buf.as_str(),
                            ev.module_or_process.as_str(),
                            ev.description.as_str(),
                        ],
                        &quick,
                    )
                })
                .map(|(i, _)| i)
                .collect()
        };

        let arc = Arc::new(indices);
        self.monitor_cache.key = Some(key);
        self.monitor_cache.indices = arc.clone();
        arc
    }

    pub(super) fn sorted_cpus(&self) -> Vec<CpuRow> {
        let mut cpus = self.snapshot.cpus.clone();
        let (col, desc) = self.cpu_sort;
        cpus.sort_by(|a, b| {
            let ord = match col {
                CpuSortCol::Index => a.cpu_index.cmp(&b.cpu_index),
                CpuSortCol::Monitored => a.monitored.cmp(&b.monitored),
                CpuSortCol::IsrCount => a.isr_count.cmp(&b.isr_count),
                CpuSortCol::HighestIsr => a.highest_isr_us.total_cmp(&b.highest_isr_us),
                CpuSortCol::DpcCount => a.dpc_count.cmp(&b.dpc_count),
                CpuSortCol::HighestDpc => a.highest_dpc_us.total_cmp(&b.highest_dpc_us),
                CpuSortCol::TotalExec => a.total_execution_ms().total_cmp(&b.total_execution_ms()),
                CpuSortCol::InterruptPct => a.interrupt_percent.total_cmp(&b.interrupt_percent),
            };
            if desc { ord.reverse() } else { ord }
        });
        cpus
    }

    pub(super) fn toggle_driver_sort(&mut self, col: DriverSortCol, cx: &mut Context<Self>) {
        if self.driver_sort.0 == col {
            self.driver_sort.1 = !self.driver_sort.1;
        } else {
            let default_desc = !matches!(col, DriverSortCol::File | DriverSortCol::Company);
            self.driver_sort = (col, default_desc);
        }
        cx.notify();
    }

    pub(super) fn toggle_process_sort(&mut self, col: ProcessSortCol, cx: &mut Context<Self>) {
        if self.process_sort.0 == col {
            self.process_sort.1 = !self.process_sort.1;
        } else {
            let default_desc = !matches!(col, ProcessSortCol::Name | ProcessSortCol::Company);
            self.process_sort = (col, default_desc);
        }
        cx.notify();
    }

    pub(super) fn toggle_cpu_sort(&mut self, col: CpuSortCol, cx: &mut Context<Self>) {
        if self.cpu_sort.0 == col {
            self.cpu_sort.1 = !self.cpu_sort.1;
        } else {
            let default_desc = !matches!(col, CpuSortCol::Index);
            self.cpu_sort = (col, default_desc);
        }
        cx.notify();
    }

    fn render_unified_titlebar(
        &self,
        palette: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_running = self.snapshot.state == SessionState::Running;
        let is_pinned = self.config.appearance.stay_on_top;
        let is_maximized = window.is_maximized();

        div()
            .flex()
            .items_center()
            .w_full()
            .h(sp(38.0))
            .pl(sp(8.0))
            .bg(palette.bg_titlebar)
            .border_b_1()
            .border_color(palette.border_subtle)
            // Left interactive zone (outside WindowControlArea::Drag so clicks never get eaten by HTCAPTION)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(8.0))
                    .flex_shrink_0()
                    .child(
                        Button::new("app-menu-btn")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Menu)
                            .tooltip("File, Edit, Tools & Help")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app_menu_open = !this.app_menu_open;
                                this.row_menu = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(6.0))
                            .pr(sp(6.0))
                            .window_control_area(WindowControlArea::Drag)
                            .child(
                                div()
                                    .size(sp(8.0))
                                    .rounded(sp(99.0))
                                    .bg(if is_running {
                                        palette.good
                                    } else {
                                        palette.accent
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(sp(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("LatencyMon-RS"),
                            ),
                    )
                    // Segmented Tab Pills (100% HTCLIENT clickable)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(2.0))
                            .p(sp(2.0))
                            .rounded(sp(7.0))
                            .bg(palette.bg_canvas)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .children(ActiveTab::ALL.iter().copied().map(|tab| {
                                let active = self.active_tab == tab;
                                let is_mon_off =
                                    tab == ActiveTab::Monitor && !self.config.monitor.enabled;
                                div()
                                    .id(SharedString::from(format!("tab-{:?}", tab)))
                                    .px(sp(10.0))
                                    .py(sp(3.5))
                                    .rounded(sp(5.0))
                                    .cursor_pointer()
                                    .text_size(sp(12.0))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .bg(if active {
                                        palette.bg_elevated
                                    } else {
                                        transparent_black()
                                    })
                                    .text_color(if active {
                                        palette.text_primary
                                    } else if is_mon_off {
                                        palette.text_muted
                                    } else {
                                        palette.text_secondary
                                    })
                                    .hover(|s| {
                                        s.bg(palette.bg_row_hover)
                                            .text_color(palette.text_primary)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.active_tab = tab;
                                        this.app_menu_open = false;
                                        this.row_menu = None;
                                        cx.notify();
                                    }))
                                    .child(tab.label())
                            })),
                    ),
            )
            // Center flexible drag spacer (moves window & double-click maximizes)
            .child(
                div()
                    .id("titlebar-drag-spacer")
                    .flex_1()
                    .h_full()
                    .min_w(sp(24.0))
                    .window_control_area(WindowControlArea::Drag),
            )
            // Right interactive toolbar zone (outside Drag area)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(6.0))
                    .pr(sp(8.0))
                    .flex_shrink_0()
                    .child(if is_running {
                        Button::new("btn-stop")
                            .danger()
                            .xsmall()
                            .icon(IconName::Square)
                            .label("Stop")
                            .tooltip("Stop Monitor (Ctrl+S)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.stop_monitoring(cx);
                            }))
                    } else {
                        Button::new("btn-start")
                            .success()
                            .xsmall()
                            .icon(IconName::Play)
                            .label("Start")
                            .tooltip("Start Monitor (Ctrl+M)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_monitoring(cx);
                            }))
                    })
                    .child(
                        Button::new("btn-export")
                            .ghost()
                            .xsmall()
                            .icon(IconName::FileText)
                            .tooltip("Export active view (data/exports/)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.export_active_view(cx);
                            })),
                    )
                    .child(
                        Button::new("btn-pin")
                            .ghost()
                            .xsmall()
                            .icon(if is_pinned {
                                IconName::Eye
                            } else {
                                IconName::EyeOff
                            })
                            .tooltip(if is_pinned {
                                "Pinned on top (click to unpin)"
                            } else {
                                "Stay on top"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_stay_on_top(cx);
                            })),
                    )
                    .child(
                        Button::new("btn-theme")
                            .ghost()
                            .xsmall()
                            .icon(if palette.is_dark {
                                IconName::Moon
                            } else {
                                IconName::Sun
                            })
                            .tooltip("Switch theme (Dark / Sapphire / Light)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cycle_theme(window, cx);
                            })),
                    )
                    .child(
                        Button::new("btn-options")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Settings)
                            .tooltip("Options...")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_options(OptionsTab::Appearance, window, cx);
                            })),
                    ),
            )
            // Native Windows Min / Max / Close controls (supports Windows 11 Snap Layouts)
            .child(
                div()
                    .flex()
                    .items_center()
                    .h_full()
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("win-ctrl-min")
                            .w(sp(40.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(palette.text_secondary)
                            .hover(|s| {
                                s.bg(palette.bg_row_hover)
                                    .text_color(palette.text_primary)
                            })
                            .window_control_area(WindowControlArea::Min)
                            .child(Icon::new(IconName::WindowMinimize).size(sp(12.0))),
                    )
                    .child(
                        div()
                            .id("win-ctrl-max")
                            .w(sp(40.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(palette.text_secondary)
                            .hover(|s| {
                                s.bg(palette.bg_row_hover)
                                    .text_color(palette.text_primary)
                            })
                            .window_control_area(WindowControlArea::Max)
                            .child(
                                Icon::new(if is_maximized {
                                    IconName::WindowRestore
                                } else {
                                    IconName::WindowMaximize
                                })
                                .size(sp(12.0)),
                            ),
                    )
                    .child(
                        div()
                            .id("win-ctrl-close")
                            .w(sp(42.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(palette.text_secondary)
                            .hover(|s| s.bg(rgb(0xe81123)).text_color(rgb(0xffffff)))
                            .window_control_area(WindowControlArea::Close)
                            .child(Icon::new(IconName::WindowClose).size(sp(12.0))),
                    ),
            )
    }

    fn render_app_menu_dropdown(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_running = self.snapshot.state == SessionState::Running;
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.app_menu_open = false;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.app_menu_open = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .top(sp(40.0))
                    .left(sp(8.0))
                    .w(sp(268.0))
                    .py(sp(6.0))
                    .rounded(sp(8.0))
                    .bg(palette.bg_elevated)
                    .border_1()
                    .border_color(palette.border_strong)
                    .shadow_lg()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(sp(2.0))
                    .child(menu_section_label("FILE", palette))
                    .child(self.menu_item(
                        "menu-start",
                        "Start Monitor",
                        "Ctrl+M",
                        !is_running,
                        palette,
                        cx.listener(|this, _, _, cx| this.start_monitoring(cx)),
                    ))
                    .child(self.menu_item(
                        "menu-stop",
                        "Stop Monitor",
                        "Ctrl+S",
                        is_running,
                        palette,
                        cx.listener(|this, _, _, cx| this.stop_monitoring(cx)),
                    ))
                    .child(self.menu_item(
                        "menu-export",
                        "Export active view...",
                        "",
                        true,
                        palette,
                        cx.listener(|this, _, _, cx| this.export_active_view(cx)),
                    ))
                    .child(self.menu_item(
                        "menu-exit",
                        "Exit",
                        "Alt+F4",
                        true,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.persist_window_state_and_stop(window);
                            cx.quit();
                        }),
                    ))
                    .child(menu_divider(palette))
                    .child(menu_section_label("EDIT", palette))
                    .child(self.menu_item(
                        "menu-copy-report",
                        "Copy report text to clipboard",
                        "Ctrl+Shift+C",
                        true,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.app_menu_open = false;
                            this.copy_report_to_clipboard(cx);
                        }),
                    ))
                    .child(self.menu_item(
                        "menu-copy-shot",
                        "Copy screenshot to clipboard",
                        "Ctrl+Shift+S",
                        true,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.copy_screenshot_to_clipboard(cx);
                        }),
                    ))
                    .child(menu_divider(palette))
                    .child(menu_section_label("TOOLS", palette))
                    .child(self.menu_item(
                        "menu-refresh",
                        "Refresh Drivers & Processes",
                        "",
                        !self.loading_inventory && !is_running,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.app_menu_open = false;
                            this.spawn_inventory_refresh(false, cx);
                        }),
                    ))
                    .child(self.menu_item(
                        "menu-idlt",
                        "In-Depth Latency Tests...",
                        "Ring-0",
                        true,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.app_menu_open = false;
                            this.active_modal = ActiveModal::InDepthTestsPlaceholder;
                            cx.notify();
                        }),
                    ))
                    .child(self.menu_item(
                        "menu-filter",
                        "Edit Display Filter...",
                        "",
                        true,
                        palette,
                        cx.listener(|this, _, window, cx| this.open_display_filter(window, cx)),
                    ))
                    .child(self.menu_item(
                        "menu-options",
                        "Options...",
                        "Ctrl+,",
                        true,
                        palette,
                        cx.listener(|this, _, window, cx| {
                            this.open_options(OptionsTab::Appearance, window, cx)
                        }),
                    ))
                    .child(menu_divider(palette))
                    .child(menu_section_label("HELP", palette))
                    .child(self.menu_item(
                        "menu-help",
                        "Documentation & Metrics Guide",
                        "F1",
                        true,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.app_menu_open = false;
                            this.active_modal = ActiveModal::Help;
                            cx.notify();
                        }),
                    ))
                    .child(self.menu_item(
                        "menu-about",
                        "About LatencyMon-RS",
                        "",
                        true,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.app_menu_open = false;
                            this.active_modal = ActiveModal::About;
                            cx.notify();
                        }),
                    )),
            )
    }

    pub(super) fn menu_item(
        &self,
        id: &'static str,
        label: &'static str,
        shortcut: &'static str,
        enabled: bool,
        palette: Palette,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .mx(sp(4.0))
            .px(sp(10.0))
            .py(sp(5.0))
            .rounded(sp(5.0))
            .flex()
            .items_center()
            .justify_between()
            .text_size(sp(12.0))
            .text_color(if enabled {
                palette.text_primary
            } else {
                palette.text_muted
            })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(palette.bg_row_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(on_click)
            })
            .child(label)
            .when(!shortcut.is_empty(), |d| {
                d.child(
                    div()
                        .font_family("Consolas")
                        .text_size(sp(10.5))
                        .text_color(palette.text_muted)
                        .child(shortcut),
                )
            })
    }

    fn render_status_bar(&self, palette: Palette) -> impl IntoElement {
        let snap = &self.snapshot;
        let dot_col = match snap.state {
            SessionState::Ready => palette.accent,
            SessionState::Running => palette.good,
            SessionState::Stopped => palette.text_muted,
            SessionState::StoppedBuffersLost => palette.crit,
        };
        let status_msg = self
            .toast_message
            .clone()
            .unwrap_or_else(|| snap.backend.label().to_string());

        div()
            .flex()
            .items_center()
            .justify_between()
            .h(sp(26.0))
            .px(sp(12.0))
            .bg(palette.bg_titlebar)
            .border_t_1()
            .border_color(palette.border_subtle)
            .text_size(sp(11.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(5.0))
                            .child(div().size(sp(7.0)).rounded(sp(99.0)).bg(dot_col))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.text_primary)
                                    .child(snap.state.label()),
                            ),
                    )
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_color(palette.text_secondary)
                            .child(format_duration_hms(snap.elapsed_secs)),
                    )
                    .child(div().text_color(palette.text_muted).child("│"))
                    .child(
                        div()
                            .text_color(palette.text_secondary)
                            .truncate()
                            .child(status_msg),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(10.0))
                    .font_family("Consolas")
                    .text_color(palette.text_muted)
                    .child(format!(
                        "Events: {} ({:.0}/s) | Lost: {}",
                        snap.etw_stats.events_processed,
                        snap.etw_stats.events_per_sec,
                        snap.etw_stats.events_lost + snap.etw_stats.buffers_lost
                    ))
                    .child(if snap.is_elevated {
                        "Admin"
                    } else {
                        "Non-Admin"
                    })
                    .child("Portable: ./data"),
            )
    }
}

impl Render for LatencyMonShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette();
        let active_content = match self.active_tab {
            ActiveTab::Main => self.render_main_tab(palette, cx).into_any_element(),
            ActiveTab::Stats => self.render_stats_tab(palette, cx).into_any_element(),
            ActiveTab::Processes => self.render_processes_tab(palette, cx).into_any_element(),
            ActiveTab::Drivers => self.render_drivers_tab(palette, cx).into_any_element(),
            ActiveTab::Cpus => self.render_cpus_tab(palette, cx).into_any_element(),
            ActiveTab::Monitor => self.render_monitor_tab(palette, cx).into_any_element(),
        };
        let modal = self.render_modal_overlay(palette, cx);
        let row_menu = self.row_menu.clone();

        div()
            .key_context("LatencyMonShell")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &StartMonitor, _, cx| this.start_monitoring(cx)))
            .on_action(cx.listener(|this, _: &StopMonitor, _, cx| this.stop_monitoring(cx)))
            .on_action(cx.listener(|this, _: &OpenOptions, window, cx| {
                this.open_options(OptionsTab::Appearance, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenHelp, _, cx| {
                this.active_modal = ActiveModal::Help;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CloseOverlay, window, cx| {
                if matches!(this.active_modal, ActiveModal::Options(_)) {
                    this.cancel_options(window, cx);
                } else {
                    this.active_modal = ActiveModal::None;
                    this.app_menu_open = false;
                    this.row_menu = None;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &CopyReport, _, cx| {
                this.copy_report_to_clipboard(cx);
            }))
            .on_action(cx.listener(|this, _: &CopyScreenshot, _, cx| {
                this.copy_screenshot_to_clipboard(cx);
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.bg_canvas)
            .text_color(palette.text_primary)
            .child(self.render_unified_titlebar(palette, window, cx))
            .child(div().flex_1().min_h_0().size_full().child(active_content))
            .child(self.render_status_bar(palette))
            .when(self.app_menu_open, |d| {
                d.child(self.render_app_menu_dropdown(palette, cx))
            })
            .when_some(row_menu, |d, menu| {
                d.child(self.render_row_context_menu(&menu, palette, cx))
            })
            .when_some(modal, |d, m| d.child(m))
    }
}
