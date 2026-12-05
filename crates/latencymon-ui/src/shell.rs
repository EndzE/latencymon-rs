use crate::icons::extract_process_icons;
use crate::session::LiveMonitorSession;
use crate::theme::{Palette, apply_theme_ui_scale, detect_windows_dark_mode, sync_gpui_theme};
use crate::widgets::{
    MeterBarSpec, render_cpu_heat_grid, render_latency_meter_bar, render_spike_timeline,
};
use crate::win32_helpers::{
    copy_window_screenshot_to_clipboard, open_in_explorer, set_active_window_topmost,
    show_file_properties,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use latencymon_core::report::{
    export_cpus_csv, export_drivers_csv, export_monitor_csv, export_processes_csv,
    format_duration_hms, render_stats_report,
};
use latencymon_core::{
    AppConfig, MeasuringMethod, MeasuringMode, PortablePaths, SessionSnapshot, SessionState,
    ThemeKind, TimelinePoint, VerdictLevel,
};
use latencymon_probe::Ring0Capability;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[inline]
fn sp(px_at_100: f32) -> Rems {
    rems(px_at_100 / 16.0)
}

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
struct RowContextMenu {
    position: Point<Pixels>,
    label: String,
    file_path: String,
    copy_line: String,
}

pub struct LatencyMonShell {
    paths: PortablePaths,
    config: AppConfig,
    draft_config: AppConfig,
    snapshot: Arc<SessionSnapshot>,
    process_icons: Arc<HashMap<String, Arc<RenderImage>>>,
    active_tab: ActiveTab,
    active_modal: ActiveModal,
    app_menu_open: bool,
    row_menu: Option<RowContextMenu>,
    toast_message: Option<String>,
    loading_inventory: bool,
    live_session: Option<LiveMonitorSession>,
    starting_session: bool,
    poll_generation: u64,
    timeline_paused: bool,
    paused_timeline: Option<Vec<TimelinePoint>>,
    timeline_hover_ratio: Option<f32>,
    timeline_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,

    // Table sorting
    driver_sort: (DriverSortCol, bool),
    process_sort: (ProcessSortCol, bool),
    cpu_sort: (CpuSortCol, bool),

    // Always-visible draggable scroll handles
    main_scroll: ScrollHandle,
    stats_scroll: ScrollHandle,
    drivers_scroll: UniformListScrollHandle,
    processes_scroll: UniformListScrollHandle,
    cpus_scroll: ScrollHandle,
    monitor_scroll: UniformListScrollHandle,
    options_scroll: ScrollHandle,

    // Live interactive search, Display Filter inputs, and UI Scaling slider
    search_input: Entity<InputState>,
    filter_include_input: Entity<InputState>,
    filter_exclude_input: Entity<InputState>,
    scale_slider: Entity<SliderState>,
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

        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Quick filter by name, path, company..."));
        let filter_include_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("e.g. nvlddmkm, dxgkrnl (comma-separated)");
            st.set_value(config.filter.include.clone(), window, cx);
            st
        });
        let filter_exclude_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("e.g. system, idle (comma-separated)");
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
            focus_handle: cx.focus_handle(),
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

        shell.spawn_inventory_refresh(cx);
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

    fn spawn_inventory_refresh(&mut self, cx: &mut Context<Self>) {
        self.loading_inventory = true;
        let excluded = self.config.cpus.excluded_cpus.clone();
        let retrieve_lists = self.config.general.retrieve_info_at_startup;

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
                this.loading_inventory = false;
                this.toast_message = Some(if retrieve_lists {
                    format!(
                        "Inventory ready — {drv_count} kernel drivers, {proc_count} processes."
                    )
                } else {
                    "System information ready (startup driver/process scan disabled in Options)."
                        .into()
                });
                if this.config.general.auto_start_analysis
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

    fn palette(&self) -> Palette {
        Palette::for_theme(self.config.appearance.theme, detect_windows_dark_mode())
    }

    fn apply_ui_scale(scale_percent: u16, window: &mut Window, cx: &mut App) {
        apply_theme_ui_scale(scale_percent, window, cx);
    }

    fn save_config(&mut self) {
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
                        this.toast_message = Some(
                            "Live ETW kernel tracing + High-Res Latency Probe active.".into(),
                        );
                        this.poll_generation = this.poll_generation.wrapping_add(1);
                        let poll_gen = this.poll_generation;
                        this.spawn_snapshot_poller(poll_gen, cx);
                    }
                    Err(err) => {
                        this.toast_message = Some(format!("{err}"));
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

    fn copy_report_to_clipboard(&mut self, cx: &mut Context<Self>) {
        let report = render_stats_report(&self.snapshot);
        cx.write_to_clipboard(ClipboardItem::new_string(report));
        self.toast_message = Some("Copied diagnostic report text to clipboard.".into());
        cx.notify();
    }

    fn export_active_view(&mut self, cx: &mut Context<Self>) {
        self.app_menu_open = false;
        let default_dir = self
            .paths
            .ensure_exports_dir()
            .unwrap_or_else(|_| self.paths.exports_dir());

        let (default_name, filter_name, ext) = match self.active_tab {
            ActiveTab::Main | ActiveTab::Stats => ("latencymon-report.txt", "Text Report", "txt"),
            ActiveTab::Drivers => ("latencymon-drivers.csv", "CSV Table", "csv"),
            ActiveTab::Processes => ("latencymon-processes.csv", "CSV Table", "csv"),
            ActiveTab::Cpus => ("latencymon-cpus.csv", "CSV Table", "csv"),
            ActiveTab::Monitor => ("latencymon-monitor.csv", "CSV Table", "csv"),
        };

        let picked = rfd::FileDialog::new()
            .set_directory(&default_dir)
            .set_file_name(default_name)
            .add_filter(filter_name, &[ext])
            .save_file();

        if let Some(path) = picked {
            let res = match self.active_tab {
                ActiveTab::Main | ActiveTab::Stats => {
                    std::fs::write(&path, render_stats_report(&self.snapshot)).map_err(Into::into)
                }
                ActiveTab::Drivers => export_drivers_csv(&self.snapshot, &path),
                ActiveTab::Processes => export_processes_csv(&self.snapshot, &path),
                ActiveTab::Cpus => export_cpus_csv(&self.snapshot, &path),
                ActiveTab::Monitor => export_monitor_csv(&self.snapshot, &path),
            };
            self.toast_message = Some(match res {
                Ok(()) => format!("Exported view to {}", path.display()),
                Err(e) => format!("Export failed: {e}"),
            });
            cx.notify();
        }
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

    fn cancel_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Restore committed UI scale if the user live-previewed another scale before cancelling.
        Self::apply_ui_scale(self.config.appearance.ui_scale_percent, window, cx);
        let committed_scale = self.config.appearance.ui_scale_percent as f32;
        self.scale_slider.update(cx, |st, cx| {
            st.set_value(committed_scale, window, cx);
        });
        self.active_modal = ActiveModal::None;
        cx.notify();
    }

    fn open_display_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn apply_draft_options(&mut self, close: bool, window: &mut Window, cx: &mut Context<Self>) {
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
        if startup_info_changed {
            self.spawn_inventory_refresh(cx);
        }
        if close {
            self.active_modal = ActiveModal::None;
        }
        self.toast_message = Some("Settings saved to portable data/config.toml.".into());
        cx.notify();
    }

    fn quick_search_query(&self, cx: &App) -> String {
        self.search_input.read(cx).value().trim().to_ascii_lowercase()
    }

    fn matches_filters(&self, haystack: &str, quick_query: &str) -> bool {
        if !self.config.filter.matches(haystack) {
            return false;
        }
        if !quick_query.is_empty() && !haystack.to_ascii_lowercase().contains(quick_query) {
            return false;
        }
        true
    }

    fn toggle_driver_sort(&mut self, col: DriverSortCol, cx: &mut Context<Self>) {
        if self.driver_sort.0 == col {
            self.driver_sort.1 = !self.driver_sort.1;
        } else {
            let default_desc = !matches!(col, DriverSortCol::File | DriverSortCol::Company);
            self.driver_sort = (col, default_desc);
        }
        cx.notify();
    }

    fn toggle_process_sort(&mut self, col: ProcessSortCol, cx: &mut Context<Self>) {
        if self.process_sort.0 == col {
            self.process_sort.1 = !self.process_sort.1;
        } else {
            let default_desc = !matches!(col, ProcessSortCol::Name | ProcessSortCol::Company);
            self.process_sort = (col, default_desc);
        }
        cx.notify();
    }

    fn toggle_cpu_sort(&mut self, col: CpuSortCol, cx: &mut Context<Self>) {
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
                        !self.loading_inventory,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.app_menu_open = false;
                            this.spawn_inventory_refresh(cx);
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

    fn menu_item(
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

    fn render_main_tab(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = &self.snapshot;
        let (banner_bg, banner_border, banner_accent, banner_icon) = match snap.conclusion.level {
            VerdictLevel::Idle => (
                palette.accent_soft,
                palette.accent,
                palette.accent,
                IconName::Info,
            ),
            VerdictLevel::Suitable => (
                palette.good_soft,
                palette.good,
                palette.good,
                IconName::CircleCheck,
            ),
            VerdictLevel::Marginal => (
                palette.warn_soft,
                palette.warn,
                palette.warn,
                IconName::TriangleAlert,
            ),
            VerdictLevel::Unsuitable => (
                palette.crit_soft,
                palette.crit,
                palette.crit,
                IconName::CircleAlert,
            ),
        };

        let isr_sub = if snap.highest_isr_driver.is_empty() {
            "No ISR routines reported yet".into()
        } else {
            format!("{} — {}", snap.highest_isr_driver, snap.highest_isr_desc)
        };
        let dpc_sub = if snap.highest_dpc_driver.is_empty() {
            "No DPC routines reported yet".into()
        } else {
            format!("{} — {}", snap.highest_dpc_driver, snap.highest_dpc_desc)
        };
        let hpf_sub = if snap.hardest_hit_process.is_empty() {
            format!("Total hard pagefaults: {}", snap.total_hard_pagefaults)
        } else {
            format!(
                "Total: {} | Hardest hit: {} ({} faults)",
                snap.total_hard_pagefaults,
                snap.hardest_hit_process,
                snap.hardest_hit_process_count
            )
        };

        let si = &snap.system_info;
        let hw_summary = format!(
            "{} • {} {} • {}C/{}T • {} GB RAM • Power: {}",
            si.os_name,
            si.hardware_vendor,
            si.hardware_model,
            si.physical_cores,
            si.logical_cpus,
            (si.total_ram_mb + 512) / 1024,
            if si.active_power_plan.is_empty() {
                "Default"
            } else {
                &si.active_power_plan
            }
        );

        let content = div()
            .flex()
            .flex_col()
            .gap(sp(10.0))
            .pl(sp(14.0))
            .pr(sp(22.0))
            .py(sp(14.0))
            // Verdict Banner Card
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(sp(12.0))
                    .p(sp(12.0))
                    .rounded(sp(8.0))
                    .bg(banner_bg)
                    .border_1()
                    .border_color(banner_border)
                    .child(
                        Icon::new(banner_icon)
                            .size(sp(18.0))
                            .text_color(banner_accent),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(sp(3.0))
                            .child(
                                div()
                                    .text_size(sp(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(snap.conclusion.headline.clone()),
                            )
                            .child(
                                div()
                                    .text_size(sp(12.0))
                                    .text_color(palette.text_secondary)
                                    .child(snap.conclusion.detail.clone()),
                            )
                            .child(
                                div()
                                    .pt(sp(2.0))
                                    .font_family("Consolas")
                                    .text_size(sp(11.0))
                                    .text_color(palette.text_muted)
                                    .child(hw_summary),
                            ),
                    ),
            )
            // KPI Strip with Windowed P95 / P99
            .child(
                div()
                    .flex()
                    .gap(sp(8.0))
                    .child(kpi_card(
                        "Current Latency",
                        format!("{:.1} µs", snap.current_latency_us),
                        palette,
                    ))
                    .child(kpi_card(
                        "Highest Latency",
                        format!("{:.1} µs", snap.highest_latency_us),
                        palette,
                    ))
                    .child(kpi_card(
                        "Average",
                        format!("{:.1} µs", snap.avg_latency_us),
                        palette,
                    ))
                    .child(kpi_card(
                        "Windowed P95",
                        format!("{:.1} µs", snap.windowed_percentiles.p95_us),
                        palette,
                    ))
                    .child(kpi_card(
                        "Windowed P99",
                        format!("{:.1} µs", snap.windowed_percentiles.p99_us),
                        palette,
                    )),
            )
            // Gradient Latency Meter Bars
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(7.0))
                    .child(render_latency_meter_bar(
                        MeterBarSpec {
                            title: &format!(
                                "Current measured {}",
                                snap.measuring_method.short_metric_name().to_ascii_lowercase()
                            ),
                            subtitle: format!(
                                "Backend: {} | Interval: {} ms | Timer Res: {}",
                                snap.backend.label(),
                                self.config.general.measuring_interval_ms,
                                si.timer_resolution_us
                                    .map(|us| format!("{:.3} ms", us / 1000.0))
                                    .unwrap_or_else(|| "N/A".into())
                            ),
                            value_us: snap.current_latency_us,
                            max_scale_us: 4000.0,
                            peak_marker_us: Some(snap.highest_latency_us),
                            placeholder_badge: None,
                        },
                        palette,
                    ))
                    .child(render_latency_meter_bar(
                        MeterBarSpec {
                            title: &format!(
                                "Highest measured {}",
                                snap.measuring_method.short_metric_name().to_ascii_lowercase()
                            ),
                            subtitle: format!(
                                "Samples: {} | Avg: {:.1} µs | P99: {:.1} µs",
                                snap.latency_sample_count,
                                snap.avg_latency_us,
                                snap.windowed_percentiles.p99_us
                            ),
                            value_us: snap.highest_latency_us,
                            max_scale_us: 4000.0,
                            peak_marker_us: None,
                            placeholder_badge: None,
                        },
                        palette,
                    ))
                    .child(render_latency_meter_bar(
                        MeterBarSpec {
                            title: "Highest reported ISR routine execution time",
                            subtitle: isr_sub,
                            value_us: snap.highest_isr_us,
                            max_scale_us: 2000.0,
                            peak_marker_us: None,
                            placeholder_badge: None,
                        },
                        palette,
                    ))
                    .child(render_latency_meter_bar(
                        MeterBarSpec {
                            title: "Highest reported DPC routine execution time",
                            subtitle: dpc_sub,
                            value_us: snap.highest_dpc_us,
                            max_scale_us: 4000.0,
                            peak_marker_us: None,
                            placeholder_badge: None,
                        },
                        palette,
                    ))
                    .child(render_latency_meter_bar(
                        MeterBarSpec {
                            title: "Highest reported hard pagefault resolution time",
                            subtitle: hpf_sub,
                            value_us: snap.highest_hpf_us,
                            max_scale_us: 5000.0,
                            peak_marker_us: None,
                            placeholder_badge: None,
                        },
                        palette,
                    ))
                    .child(render_latency_meter_bar(
                        MeterBarSpec {
                            title: "Highest measured SMI / CPU stall",
                            subtitle: Ring0Capability::SmiAndCpuStallMeasurement
                                .placeholder_reason()
                                .into(),
                            value_us: 0.0,
                            max_scale_us: 500.0,
                            peak_marker_us: None,
                            placeholder_badge: Some("Requires Kernel Driver (Planned)"),
                        },
                        palette,
                    )),
            )
            // Live Scrolling Spike Timeline with interactive hover crosshair, tooltip, and Pause/Resume
            .child(render_spike_timeline(
                if self.timeline_paused {
                    self.paused_timeline
                        .clone()
                        .unwrap_or_else(|| snap.timeline.clone())
                } else {
                    snap.timeline.clone()
                },
                self.timeline_paused,
                self.timeline_hover_ratio,
                self.timeline_bounds.clone(),
                {
                    let ent = cx.entity().clone();
                    move |ratio, _window, cx| {
                        ent.update(cx, |this, cx| {
                            if this.timeline_hover_ratio != ratio {
                                this.timeline_hover_ratio = ratio;
                                cx.notify();
                            }
                        });
                    }
                },
                cx.listener(|this, _, _, cx| {
                    if this.timeline_paused {
                        this.timeline_paused = false;
                        this.paused_timeline = None;
                    } else {
                        this.timeline_paused = true;
                        this.paused_timeline = Some(this.snapshot.timeline.clone());
                    }
                    cx.notify();
                }),
                palette,
            ))
            // Top Offenders Quick Card (Top 3 DPC/ISR Drivers + Top 3 Hard-Pagefaulting Processes)
            .child(self.render_top_offenders_card(palette, cx));

        scrollable_panel("scroll-main", &self.main_scroll, content)
    }

    fn render_top_offenders_card(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut top_drivers: Vec<_> = self
            .snapshot
            .drivers
            .iter()
            .filter(|d| d.isr_count > 0 || d.dpc_count > 0)
            .collect();
        top_drivers.sort_by(|a, b| {
            b.highest_execution_us()
                .total_cmp(&a.highest_execution_us())
        });
        top_drivers.truncate(3);

        let mut top_procs: Vec<_> = self
            .snapshot
            .processes
            .iter()
            .filter(|p| p.hard_pagefaults > 0)
            .collect();
        top_procs.sort_by(|a, b| {
            b.hard_pagefaults
                .cmp(&a.hard_pagefaults)
                .then_with(|| b.highest_resolution_us.total_cmp(&a.highest_resolution_us))
        });
        top_procs.truncate(3);

        let drivers_card = div()
            .flex_1()
            .min_w_0()
            .p(sp(12.0))
            .rounded(sp(8.0))
            .bg(palette.bg_surface)
            .border_1()
            .border_color(palette.border_subtle)
            .flex()
            .flex_col()
            .gap(sp(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(sp(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Top Drivers (Highest DPC / ISR)"),
                    )
                    .child(
                        div()
                            .id("top-offenders-open-drivers")
                            .cursor_pointer()
                            .text_size(sp(11.0))
                            .text_color(palette.accent)
                            .hover(|s| s.underline())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_tab = ActiveTab::Drivers;
                                cx.notify();
                            }))
                            .child("View all →"),
                    ),
            )
            .children(if top_drivers.is_empty() {
                vec![
                    div()
                        .py(sp(10.0))
                        .text_size(sp(11.5))
                        .text_color(palette.text_muted)
                        .child("Start monitoring to rank drivers by peak ISR/DPC execution time.")
                        .into_any_element(),
                ]
            } else {
                top_drivers
                    .into_iter()
                    .enumerate()
                    .map(|(i, d)| {
                        let highest_us = d.highest_execution_us();
                        let val_color = if highest_us >= 2000.0 {
                            palette.crit
                        } else if highest_us >= 500.0 {
                            palette.warn
                        } else {
                            palette.good
                        };
                        let name = d.file_name.clone();
                        let desc = if d.description.is_empty() {
                            d.company.clone()
                        } else {
                            d.description.clone()
                        };
                        let path = d.full_path.clone();
                        let copy_text = format!(
                            "{}\tISRs:{}\tDPCs:{}\tHighest:{:.4}ms\t{}\t{}",
                            d.file_name,
                            d.isr_count,
                            d.dpc_count,
                            highest_us / 1000.0,
                            d.company,
                            d.description
                        );

                        div()
                            .id(SharedString::from(format!("top-drv-{i}")))
                            .w_full()
                            .px(sp(8.0))
                            .py(sp(5.0))
                            .rounded(sp(5.0))
                            .bg(palette.bg_elevated)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .hover(|s| s.bg(palette.bg_row_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(sp(8.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_tab = ActiveTab::Drivers;
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.app_menu_open = false;
                                    this.row_menu = Some(RowContextMenu {
                                        position: ev.position,
                                        label: name.clone(),
                                        file_path: path.clone(),
                                        copy_line: copy_text.clone(),
                                    });
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(sp(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(palette.text_primary)
                                            .truncate()
                                            .child(d.file_name.clone()),
                                    )
                                    .when(!desc.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_size(sp(10.5))
                                                .text_color(palette.text_muted)
                                                .truncate()
                                                .child(desc),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(sp(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(val_color)
                                            .child(format!("{:.1} µs", highest_us)),
                                    )
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(sp(10.0))
                                            .text_color(palette.text_muted)
                                            .child(format!(
                                                "{} DPC / {} ISR",
                                                d.dpc_count, d.isr_count
                                            )),
                                    ),
                            )
                            .into_any_element()
                    })
                    .collect()
            });

        let procs_card = div()
            .flex_1()
            .min_w_0()
            .p(sp(12.0))
            .rounded(sp(8.0))
            .bg(palette.bg_surface)
            .border_1()
            .border_color(palette.border_subtle)
            .flex()
            .flex_col()
            .gap(sp(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(sp(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Top Processes (Hard Pagefaults)"),
                    )
                    .child(
                        div()
                            .id("top-offenders-open-procs")
                            .cursor_pointer()
                            .text_size(sp(11.0))
                            .text_color(palette.accent)
                            .hover(|s| s.underline())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_tab = ActiveTab::Processes;
                                cx.notify();
                            }))
                            .child("View all →"),
                    ),
            )
            .children(if top_procs.is_empty() {
                vec![
                    div()
                        .py(sp(10.0))
                        .text_size(sp(11.5))
                        .text_color(palette.text_muted)
                        .child("No hard pagefaults recorded yet.")
                        .into_any_element(),
                ]
            } else {
                top_procs
                    .into_iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let icon_img = if !p.full_path.is_empty() {
                            self.process_icons
                                .get(&p.full_path.to_ascii_lowercase())
                                .cloned()
                        } else {
                            None
                        };
                        let name = p.image_name.clone();
                        let desc = if p.description.is_empty() {
                            format!("PID {}", p.pid)
                        } else {
                            format!("PID {} — {}", p.pid, p.description)
                        };
                        let path = p.full_path.clone();
                        let copy_text = format!(
                            "{}\tPID:{}\tHardPagefaults:{}\tHighest:{:.1}us\t{}\t{}",
                            p.image_name,
                            p.pid,
                            p.hard_pagefaults,
                            p.highest_resolution_us,
                            p.company,
                            p.description
                        );

                        div()
                            .id(SharedString::from(format!("top-proc-{i}")))
                            .w_full()
                            .px(sp(8.0))
                            .py(sp(5.0))
                            .rounded(sp(5.0))
                            .bg(palette.bg_elevated)
                            .border_1()
                            .border_color(palette.border_subtle)
                            .hover(|s| s.bg(palette.bg_row_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(sp(8.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_tab = ActiveTab::Processes;
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.app_menu_open = false;
                                    this.row_menu = Some(RowContextMenu {
                                        position: ev.position,
                                        label: name.clone(),
                                        file_path: path.clone(),
                                        copy_line: copy_text.clone(),
                                    });
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(sp(8.0))
                                    .child(if let Some(render_img) = icon_img {
                                        img(render_img)
                                            .w(sp(16.0))
                                            .h(sp(16.0))
                                            .flex_shrink_0()
                                            .into_any_element()
                                    } else {
                                        Icon::new(IconName::Cpu)
                                            .size(sp(14.0))
                                            .text_color(palette.text_muted)
                                            .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .font_family("Consolas")
                                                    .text_size(sp(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(palette.text_primary)
                                                    .truncate()
                                                    .child(p.image_name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(sp(10.5))
                                                    .text_color(palette.text_muted)
                                                    .truncate()
                                                    .child(desc),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(sp(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.warn)
                                            .child(format!("{} faults", p.hard_pagefaults)),
                                    )
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(sp(10.0))
                                            .text_color(palette.text_muted)
                                            .child(format!("max {:.1} µs", p.highest_resolution_us)),
                                    ),
                            )
                            .into_any_element()
                    })
                    .collect()
            });

        div().flex().gap(sp(10.0)).child(drivers_card).child(procs_card)
    }

    fn render_stats_tab(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let report_text = render_stats_report(&self.snapshot);
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .gap(sp(10.0))
            .p(sp(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(sp(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Full Diagnostic Report (LatencyMon Format)"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(sp(6.0))
                            .child(
                                Button::new("stats-copy")
                                    .secondary()
                                    .xsmall()
                                    .icon(IconName::Copy)
                                    .label("Copy Report Text")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.copy_report_to_clipboard(cx);
                                    })),
                            )
                            .child(
                                Button::new("stats-export")
                                    .secondary()
                                    .xsmall()
                                    .icon(IconName::FileText)
                                    .label("Export .txt")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.export_active_view(cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .rounded(sp(8.0))
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .overflow_hidden()
                    .child(scrollable_panel(
                        "scroll-stats",
                        &self.stats_scroll,
                        div()
                            .pl(sp(14.0))
                            .pr(sp(22.0))
                            .py(sp(12.0))
                            .font_family("Consolas")
                            .text_size(sp(12.0))
                            .text_color(palette.text_primary)
                            .child(report_text),
                    )),
            )
    }

    fn render_drivers_tab(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let quick = self.quick_search_query(cx);
        let mut rows: Vec<_> = self
            .snapshot
            .drivers
            .iter()
            .filter(|d| {
                self.matches_filters(
                    &format!(
                        "{} {} {} {} {}",
                        d.file_name, d.description, d.company, d.version, d.full_path
                    ),
                    &quick,
                )
            })
            .cloned()
            .collect();

        let (col, desc) = self.driver_sort;
        rows.sort_by(|a, b| {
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

        let total_rows = rows.len();
        let show_grid = self.config.appearance.show_grid_lines;
        let rows_arc = Arc::new(rows);
        let entity = cx.entity().clone();

        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .gap(sp(8.0))
            .p(sp(14.0))
            .child(self.render_table_toolbar(
                format!(
                    "Loaded Kernel Drivers ({} / {})",
                    total_rows,
                    self.snapshot.drivers.len()
                ),
                "Right-click any driver to inspect properties or open in Explorer",
                palette,
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .rounded(sp(8.0))
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .overflow_hidden()
                    // Sticky sortable column headers
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .pl(sp(10.0))
                            .pr(sp(22.0))
                            .py(sp(7.0))
                            .bg(palette.bg_elevated)
                            .border_b_1()
                            .border_color(palette.border_subtle)
                            .text_size(sp(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_secondary)
                            .child(sort_hdr(
                                "hdr-drv-file",
                                "Driver file",
                                sp(165.0),
                                col == DriverSortCol::File,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_driver_sort(DriverSortCol::File, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-drv-isr",
                                "ISR count",
                                sp(82.0),
                                col == DriverSortCol::IsrCount,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_driver_sort(DriverSortCol::IsrCount, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-drv-dpc",
                                "DPC count",
                                sp(82.0),
                                col == DriverSortCol::DpcCount,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_driver_sort(DriverSortCol::DpcCount, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-drv-hi",
                                "Highest (ms)",
                                sp(108.0),
                                col == DriverSortCol::HighestExec,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_driver_sort(DriverSortCol::HighestExec, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-drv-tot",
                                "Total (ms)",
                                sp(98.0),
                                col == DriverSortCol::TotalExec,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_driver_sort(DriverSortCol::TotalExec, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-drv-co",
                                "Company",
                                sp(160.0),
                                col == DriverSortCol::Company,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_driver_sort(DriverSortCol::Company, cx)
                                }),
                            ))
                            .child(div().flex_1().child("Description")),
                    )
                    .child(if total_rows == 0 {
                        empty_table_state(
                            if self.loading_inventory {
                                "Enumerating loaded kernel drivers..."
                            } else {
                                "No drivers match the current filter."
                            },
                            palette,
                        )
                        .into_any_element()
                    } else {
                        let list_rows = rows_arc.clone();
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .size_full()
                            .child(
                                uniform_list(
                                    "drivers-uniform-list",
                                    total_rows,
                                    move |range, _window, _cx| {
                                        let mut items = Vec::with_capacity(range.len());
                                        for idx in range {
                                            let d = &list_rows[idx];
                                            let alt = idx % 2 == 1;
                                            let label = d.file_name.clone();
                                            let path = d.full_path.clone();
                                            let copy_line = format!(
                                                "{}\t{}\t{}\t{:.4}\t{:.4}\t{}\t{}",
                                                d.file_name,
                                                d.isr_count,
                                                d.dpc_count,
                                                d.highest_execution_ms(),
                                                d.total_execution_ms(),
                                                d.company,
                                                d.description
                                            );
                                            let ent = entity.clone();

                                            items.push(
                                                div()
                                                    .id(SharedString::from(format!("drv-{idx}")))
                                                    .w_full()
                                                    .h(sp(28.0))
                                                    .flex()
                                                    .items_center()
                                                    .pl(sp(10.0))
                                                    .pr(sp(22.0))
                                                    .bg(if alt {
                                                        palette.bg_row_alt
                                                    } else {
                                                        palette.bg_surface
                                                    })
                                                    .when(show_grid, |el| {
                                                        el.border_b_1()
                                                            .border_color(palette.border_subtle)
                                                    })
                                                    .hover(|s| s.bg(palette.bg_row_hover))
                                                    .text_size(sp(12.0))
                                                    .on_mouse_down(
                                                        MouseButton::Right,
                                                        move |ev: &MouseDownEvent, window, cx| {
                                                            cx.stop_propagation();
                                                            let vp = window.viewport_size();
                                                            let mx = ev.position.x.min(vp.width - px(245.0)).max(px(8.0));
                                                            let my = ev.position.y.min(vp.height - px(140.0)).max(px(42.0));
                                                            ent.update(cx, |this, cx| {
                                                                this.row_menu =
                                                                    Some(RowContextMenu {
                                                                        position: point(mx, my),
                                                                        label: label.clone(),
                                                                        file_path: path.clone(),
                                                                        copy_line: copy_line
                                                                            .clone(),
                                                                    });
                                                                this.app_menu_open = false;
                                                                cx.notify();
                                                            });
                                                        },
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(165.0))
                                                            .pr(sp(8.0))
                                                            .font_family("Consolas")
                                                            .text_color(palette.text_primary)
                                                            .truncate()
                                                            .child(d.file_name.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(82.0))
                                                            .font_family("Consolas")
                                                            .text_color(palette.text_secondary)
                                                            .child(d.isr_count.to_string()),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(82.0))
                                                            .font_family("Consolas")
                                                            .text_color(palette.text_secondary)
                                                            .child(d.dpc_count.to_string()),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(108.0))
                                                            .font_family("Consolas")
                                                            .text_color(if d.highest_execution_us() > 0.0 {
                                                                palette.severity_color(
                                                                    d.highest_execution_us(),
                                                                    500.0,
                                                                    1000.0,
                                                                    2000.0,
                                                                )
                                                            } else {
                                                                palette.text_muted
                                                            })
                                                            .child(format!(
                                                                "{:.4}",
                                                                d.highest_execution_ms()
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(98.0))
                                                            .font_family("Consolas")
                                                            .text_color(palette.text_secondary)
                                                            .child(format!(
                                                                "{:.4}",
                                                                d.total_execution_ms()
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(160.0))
                                                            .pr(sp(8.0))
                                                            .text_color(palette.text_secondary)
                                                            .truncate()
                                                            .child(d.company.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .text_color(palette.text_secondary)
                                                            .truncate()
                                                            .child(d.description.clone()),
                                                    ),
                                            );
                                        }
                                        items
                                    },
                                )
                                .size_full()
                                .track_scroll(&self.drivers_scroll),
                            )
                            .child(
                                Scrollbar::vertical(&self.drivers_scroll)
                                    .id("drivers-scrollbar")
                                    .mode(ScrollbarMode::Always),
                            )
                            .into_any_element()
                    }),
            )
    }

    fn render_processes_tab(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let quick = self.quick_search_query(cx);
        let mut rows: Vec<_> = self
            .snapshot
            .processes
            .iter()
            .filter(|p| {
                self.matches_filters(
                    &format!(
                        "{} {} {} {} {}",
                        p.image_name, p.pid, p.description, p.company, p.full_path
                    ),
                    &quick,
                )
            })
            .cloned()
            .collect();

        let (col, desc) = self.process_sort;
        rows.sort_by(|a, b| {
            let ord = match col {
                ProcessSortCol::Name => a
                    .image_name
                    .to_ascii_lowercase()
                    .cmp(&b.image_name.to_ascii_lowercase()),
                ProcessSortCol::Pid => a.pid.cmp(&b.pid),
                ProcessSortCol::HardPagefaults => a
                    .hard_pagefaults
                    .cmp(&b.hard_pagefaults)
                    .then_with(|| {
                        a.image_name
                            .to_ascii_lowercase()
                            .cmp(&b.image_name.to_ascii_lowercase())
                    }),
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

        let total_rows = rows.len();
        let show_grid = self.config.appearance.show_grid_lines;
        let rows_arc = Arc::new(rows);
        let entity = cx.entity().clone();

        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .gap(sp(8.0))
            .p(sp(14.0))
            .child(self.render_table_toolbar(
                format!(
                    "Processes & Hard Pagefaults ({} / {})",
                    total_rows,
                    self.snapshot.processes.len()
                ),
                "Right-click any process to inspect properties or open in Explorer",
                palette,
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .rounded(sp(8.0))
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .pl(sp(10.0))
                            .pr(sp(22.0))
                            .py(sp(7.0))
                            .bg(palette.bg_elevated)
                            .border_b_1()
                            .border_color(palette.border_subtle)
                            .text_size(sp(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_secondary)
                            .child(sort_hdr(
                                "hdr-proc-name",
                                "Process",
                                sp(195.0),
                                col == ProcessSortCol::Name,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_process_sort(ProcessSortCol::Name, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-proc-pid",
                                "PID",
                                sp(70.0),
                                col == ProcessSortCol::Pid,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_process_sort(ProcessSortCol::Pid, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-proc-hpf",
                                "Hard pagefaults",
                                sp(120.0),
                                col == ProcessSortCol::HardPagefaults,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_process_sort(ProcessSortCol::HardPagefaults, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-proc-hi",
                                "Highest (µs)",
                                sp(105.0),
                                col == ProcessSortCol::HighestRes,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_process_sort(ProcessSortCol::HighestRes, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-proc-tot",
                                "Total (ms)",
                                sp(95.0),
                                col == ProcessSortCol::TotalRes,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_process_sort(ProcessSortCol::TotalRes, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-proc-co",
                                "Company",
                                sp(155.0),
                                col == ProcessSortCol::Company,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_process_sort(ProcessSortCol::Company, cx)
                                }),
                            ))
                            .child(div().flex_1().child("Description")),
                    )
                    .child(if total_rows == 0 {
                        empty_table_state(
                            if self.loading_inventory {
                                "Enumerating running processes..."
                            } else {
                                "No processes match the current filter."
                            },
                            palette,
                        )
                        .into_any_element()
                    } else {
                        let list_rows = rows_arc.clone();
                        let icons_map = self.process_icons.clone();
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .size_full()
                            .child(
                                uniform_list(
                                    "processes-uniform-list",
                                    total_rows,
                                    move |range, _window, _cx| {
                                        let mut items = Vec::with_capacity(range.len());
                                        for idx in range {
                                            let p = &list_rows[idx];
                                            let alt = idx % 2 == 1;
                                            let label = format!("{} (PID {})", p.image_name, p.pid);
                                            let path = p.full_path.clone();
                                            let icon_img = if !p.full_path.is_empty() {
                                                icons_map
                                                    .get(&p.full_path.to_ascii_lowercase())
                                                    .cloned()
                                            } else {
                                                None
                                            };
                                            let copy_line = format!(
                                                "{}\t{}\t{}\t{:.2}\t{:.4}\t{}\t{}",
                                                p.image_name,
                                                p.pid,
                                                p.hard_pagefaults,
                                                p.highest_resolution_us,
                                                p.total_resolution_ms(),
                                                p.company,
                                                p.description
                                            );
                                            let ent = entity.clone();

                                            items.push(
                                                div()
                                                    .id(SharedString::from(format!("proc-{idx}")))
                                                    .w_full()
                                                    .h(sp(28.0))
                                                    .flex()
                                                    .items_center()
                                                    .pl(sp(10.0))
                                                    .pr(sp(22.0))
                                                    .bg(if alt {
                                                        palette.bg_row_alt
                                                    } else {
                                                        palette.bg_surface
                                                    })
                                                    .when(show_grid, |el| {
                                                        el.border_b_1()
                                                            .border_color(palette.border_subtle)
                                                    })
                                                    .hover(|s| s.bg(palette.bg_row_hover))
                                                    .text_size(sp(12.0))
                                                    .on_mouse_down(
                                                        MouseButton::Right,
                                                        move |ev: &MouseDownEvent, window, cx| {
                                                            cx.stop_propagation();
                                                            let vp = window.viewport_size();
                                                            let mx = ev.position.x.min(vp.width - px(245.0)).max(px(8.0));
                                                            let my = ev.position.y.min(vp.height - px(140.0)).max(px(42.0));
                                                            ent.update(cx, |this, cx| {
                                                                this.row_menu =
                                                                    Some(RowContextMenu {
                                                                        position: point(mx, my),
                                                                        label: label.clone(),
                                                                        file_path: path.clone(),
                                                                        copy_line: copy_line
                                                                            .clone(),
                                                                    });
                                                                this.app_menu_open = false;
                                                                cx.notify();
                                                            });
                                                        },
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(195.0))
                                                            .pr(sp(8.0))
                                                            .flex()
                                                            .items_center()
                                                            .gap(sp(7.0))
                                                            .child(match icon_img {
                                                                Some(render_img) => img(
                                                                    ImageSource::Render(render_img),
                                                                )
                                                                .size(sp(15.0))
                                                                .flex_shrink_0()
                                                                .into_any_element(),
                                                                None => Icon::new(IconName::Cpu)
                                                                    .size(sp(14.0))
                                                                    .text_color(palette.text_muted)
                                                                    .flex_shrink_0()
                                                                    .into_any_element(),
                                                            })
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .font_family("Consolas")
                                                                    .text_color(palette.text_primary)
                                                                    .truncate()
                                                                    .child(p.image_name.clone()),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(70.0))
                                                            .font_family("Consolas")
                                                            .text_color(palette.text_muted)
                                                            .child(p.pid.to_string()),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(120.0))
                                                            .font_family("Consolas")
                                                            .text_color(if p.hard_pagefaults > 0 {
                                                                palette.warn
                                                            } else {
                                                                palette.text_secondary
                                                            })
                                                            .child(p.hard_pagefaults.to_string()),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(105.0))
                                                            .font_family("Consolas")
                                                            .text_color(palette.text_secondary)
                                                            .child(format!(
                                                                "{:.1}",
                                                                p.highest_resolution_us
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(95.0))
                                                            .font_family("Consolas")
                                                            .text_color(palette.text_secondary)
                                                            .child(format!(
                                                                "{:.3}",
                                                                p.total_resolution_ms()
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(155.0))
                                                            .pr(sp(8.0))
                                                            .text_color(palette.text_secondary)
                                                            .truncate()
                                                            .child(p.company.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .text_color(palette.text_secondary)
                                                            .truncate()
                                                            .child(p.description.clone()),
                                                    ),
                                            );
                                        }
                                        items
                                    },
                                )
                                .size_full()
                                .track_scroll(&self.processes_scroll),
                            )
                            .child(
                                Scrollbar::vertical(&self.processes_scroll)
                                    .id("processes-scrollbar")
                                    .mode(ScrollbarMode::Always),
                            )
                            .into_any_element()
                    }),
            )
    }

    fn render_cpus_tab(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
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

        let content = div()
            .flex()
            .flex_col()
            .gap(sp(10.0))
            .pl(sp(14.0))
            .pr(sp(22.0))
            .py(sp(14.0))
            .child(render_cpu_heat_grid(&self.snapshot.cpus, palette))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(sp(8.0))
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .px(sp(10.0))
                            .py(sp(7.0))
                            .bg(palette.bg_elevated)
                            .border_b_1()
                            .border_color(palette.border_subtle)
                            .text_size(sp(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_secondary)
                            .child(sort_hdr(
                                "hdr-cpu-idx",
                                "CPU",
                                sp(85.0),
                                col == CpuSortCol::Index,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_cpu_sort(CpuSortCol::Index, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-cpu-mon",
                                "Monitored",
                                sp(90.0),
                                col == CpuSortCol::Monitored,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_cpu_sort(CpuSortCol::Monitored, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-cpu-isr",
                                "ISR count",
                                sp(95.0),
                                col == CpuSortCol::IsrCount,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_cpu_sort(CpuSortCol::IsrCount, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-cpu-hisr",
                                "Highest ISR (µs)",
                                sp(125.0),
                                col == CpuSortCol::HighestIsr,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_cpu_sort(CpuSortCol::HighestIsr, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-cpu-dpc",
                                "DPC count",
                                sp(95.0),
                                col == CpuSortCol::DpcCount,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_cpu_sort(CpuSortCol::DpcCount, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-cpu-hdpc",
                                "Highest DPC (µs)",
                                sp(125.0),
                                col == CpuSortCol::HighestDpc,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_cpu_sort(CpuSortCol::HighestDpc, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-cpu-tot",
                                "Total exec (ms)",
                                sp(120.0),
                                col == CpuSortCol::TotalExec,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_cpu_sort(CpuSortCol::TotalExec, cx)
                                }),
                            ))
                            .child(sort_hdr(
                                "hdr-cpu-pct",
                                "Interrupt %",
                                sp(100.0),
                                col == CpuSortCol::InterruptPct,
                                desc,
                                palette,
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_cpu_sort(CpuSortCol::InterruptPct, cx)
                                }),
                            )),
                    )
                    .children(cpus.iter().enumerate().map(|(idx, c)| {
                        let eff = c.efficiency.badge();
                        let cpu_label = if eff.is_empty() {
                            format!("CPU {}", c.cpu_index)
                        } else {
                            format!("CPU {} ({eff})", c.cpu_index)
                        };
                        div()
                            .flex()
                            .items_center()
                            .px(sp(10.0))
                            .py(sp(5.0))
                            .bg(if idx % 2 == 1 {
                                palette.bg_row_alt
                            } else {
                                palette.bg_surface
                            })
                            .when(self.config.appearance.show_grid_lines, |el| {
                                el.border_b_1().border_color(palette.border_subtle)
                            })
                            .text_size(sp(12.0))
                            .font_family("Consolas")
                            .child(
                                div()
                                    .w(sp(85.0))
                                    .text_color(palette.text_primary)
                                    .child(cpu_label),
                            )
                            .child(
                                div()
                                    .w(sp(90.0))
                                    .text_color(if c.monitored {
                                        palette.good
                                    } else {
                                        palette.text_muted
                                    })
                                    .child(if c.monitored { "Active" } else { "Excluded" }),
                            )
                            .child(
                                div()
                                    .w(sp(95.0))
                                    .text_color(palette.text_secondary)
                                    .child(c.isr_count.to_string()),
                            )
                            .child(
                                div()
                                    .w(sp(125.0))
                                    .text_color(palette.text_secondary)
                                    .child(format!("{:.1}", c.highest_isr_us)),
                            )
                            .child(
                                div()
                                    .w(sp(95.0))
                                    .text_color(palette.text_secondary)
                                    .child(c.dpc_count.to_string()),
                            )
                            .child(
                                div()
                                    .w(sp(125.0))
                                    .text_color(palette.text_secondary)
                                    .child(format!("{:.1}", c.highest_dpc_us)),
                            )
                            .child(
                                div()
                                    .w(sp(120.0))
                                    .text_color(palette.text_secondary)
                                    .child(format!("{:.3}", c.total_execution_ms())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(palette.text_secondary)
                                    .child(format!("{:.2}%", c.interrupt_percent)),
                            )
                    })),
            );

        scrollable_panel("scroll-cpus", &self.cpus_scroll, content)
    }

    fn render_monitor_tab(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.config.monitor.enabled;
        let quick = self.quick_search_query(cx);
        let events: Vec<_> = self
            .snapshot
            .monitor_events
            .iter()
            .filter(|ev| {
                self.matches_filters(
                    &format!(
                        "{} {} {} {}",
                        ev.kind.label(),
                        ev.cpu_index,
                        ev.module_or_process,
                        ev.description
                    ),
                    &quick,
                )
            })
            .cloned()
            .collect();
        let total = events.len();
        let events_arc = Arc::new(events);
        let show_grid = self.config.appearance.show_grid_lines;

        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .gap(sp(10.0))
            .p(sp(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(sp(10.0))
                    .p(sp(10.0))
                    .rounded(sp(8.0))
                    .bg(if enabled {
                        palette.accent_soft
                    } else {
                        palette.bg_surface
                    })
                    .border_1()
                    .border_color(if enabled {
                        palette.accent
                    } else {
                        palette.border_subtle
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(sp(2.0))
                            .child(
                                div()
                                    .text_size(sp(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child(if enabled {
                                        format!(
                                            "Live Event Monitor Recording: Enabled ({} events)",
                                            self.snapshot.monitor_events.len()
                                        )
                                    } else {
                                        "Live Event Monitor Recording: Disabled (Default)".into()
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(sp(11.5))
                                    .text_color(palette.text_secondary)
                                    .child(format!(
                                        "Thresholds: DPC ≥ {} µs ({}) | ISR ≥ {} µs ({}) | Hard Pagefaults ({}). Recording individual events adds minor overhead.",
                                        self.config.monitor.min_dpc_us,
                                        if self.config.monitor.record_dpcs { "on" } else { "off" },
                                        self.config.monitor.min_isr_us,
                                        if self.config.monitor.record_isrs { "on" } else { "off" },
                                        if self.config.monitor.record_hard_pagefaults { "on" } else { "off" },
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(6.0))
                            .child(
                                div().w(sp(210.0)).child(
                                    Input::new(&self.search_input).cleanable(true).xsmall(),
                                ),
                            )
                            .child(
                                Button::new("btn-toggle-monitor")
                                    .secondary()
                                    .xsmall()
                                    .label(if enabled {
                                        "Disable Recording"
                                    } else {
                                        "Enable Event Recording"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.config.monitor.enabled = !this.config.monitor.enabled;
                                        if let Some(session) = &this.live_session {
                                            session.update_monitor_config(this.config.monitor.clone());
                                        }
                                        this.save_config();
                                        this.toast_message = Some(if this.config.monitor.enabled {
                                            "Live event monitor recording enabled.".into()
                                        } else {
                                            "Live event monitor recording disabled.".into()
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("btn-monitor-filter")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Settings2)
                                    .label("Display Filter")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_display_filter(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .rounded(sp(8.0))
                    .bg(palette.bg_surface)
                    .border_1()
                    .border_color(palette.border_subtle)
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .pl(sp(10.0))
                            .pr(sp(22.0))
                            .py(sp(7.0))
                            .bg(palette.bg_elevated)
                            .border_b_1()
                            .border_color(palette.border_subtle)
                            .text_size(sp(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_secondary)
                            .child(div().w(sp(90.0)).child("Time (s)"))
                            .child(div().w(sp(115.0)).child("Type"))
                            .child(div().w(sp(60.0)).child("CPU"))
                            .child(div().w(sp(115.0)).child("Duration (µs)"))
                            .child(div().w(sp(180.0)).child("Driver / Process"))
                            .child(div().flex_1().child("Description")),
                    )
                    .child(if total == 0 {
                        empty_table_state(
                            "No threshold-exceeding events recorded yet. Enable recording and press Start (Ctrl+M).",
                            palette,
                        )
                        .into_any_element()
                    } else {
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .size_full()
                            .child(
                                uniform_list(
                                    "monitor-uniform-list",
                                    total,
                                    move |range, _window, _cx| {
                                        range
                                            .map(|idx| {
                                                let ev = &events_arc[idx];
                                                div()
                                                    .w_full()
                                                    .h(sp(26.0))
                                                    .flex()
                                                    .items_center()
                                                    .pl(sp(10.0))
                                                    .pr(sp(22.0))
                                                    .bg(if idx % 2 == 1 {
                                                        palette.bg_row_alt
                                                    } else {
                                                        palette.bg_surface
                                                    })
                                                    .when(show_grid, |el| {
                                                        el.border_b_1()
                                                            .border_color(palette.border_subtle)
                                                    })
                                                    .text_size(sp(12.0))
                                                    .font_family("Consolas")
                                                    .child(
                                                        div()
                                                            .w(sp(90.0))
                                                            .text_color(palette.text_muted)
                                                            .child(format!("{:.3}", ev.elapsed_secs)),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(115.0))
                                                            .text_color(palette.text_primary)
                                                            .child(ev.kind.label()),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(60.0))
                                                            .text_color(palette.text_secondary)
                                                            .child(ev.cpu_index.to_string()),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(115.0))
                                                            .text_color(palette.severity_color(
                                                                ev.duration_us,
                                                                500.0,
                                                                1000.0,
                                                                2000.0,
                                                            ))
                                                            .child(format!("{:.1}", ev.duration_us)),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(sp(180.0))
                                                            .text_color(palette.text_primary)
                                                            .truncate()
                                                            .child(ev.module_or_process.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .text_color(palette.text_secondary)
                                                            .truncate()
                                                            .child(ev.description.clone()),
                                                    )
                                            })
                                            .collect()
                                    },
                                )
                                .size_full()
                                .track_scroll(&self.monitor_scroll),
                            )
                            .child(
                                Scrollbar::vertical(&self.monitor_scroll)
                                    .id("monitor-scrollbar")
                                    .mode(ScrollbarMode::Always),
                            )
                            .into_any_element()
                    }),
            )
    }

    fn render_table_toolbar(
        &self,
        title: String,
        hint: &'static str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let filter_active = self.config.filter.is_active();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(sp(10.0))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(sp(10.0))
                    .child(
                        div()
                            .text_size(sp(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(sp(11.0))
                            .text_color(palette.text_muted)
                            .child(hint),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(6.0))
                    .child(
                        div()
                            .w(sp(240.0))
                            .child(Input::new(&self.search_input).cleanable(true).xsmall()),
                    )
                    .child(
                        Button::new("tbl-refresh-btn")
                            .ghost()
                            .xsmall()
                            .icon(IconName::RefreshCw)
                            .tooltip("Refresh drivers & processes")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.spawn_inventory_refresh(cx);
                            })),
                    )
                    .child(
                        Button::new("tbl-filter-btn")
                            .secondary()
                            .xsmall()
                            .icon(IconName::Settings2)
                            .label(if filter_active {
                                "Display Filter (Active)"
                            } else {
                                "Display Filter"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_display_filter(window, cx);
                            })),
                    ),
            )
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

    fn render_modal_overlay(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        match self.active_modal {
            ActiveModal::None => None,
            ActiveModal::Options(tab) => {
                Some(self.render_options_modal(tab, palette, cx).into_any_element())
            }
            ActiveModal::DisplayFilter => {
                Some(self.render_filter_modal(palette, cx).into_any_element())
            }
            ActiveModal::InDepthTestsPlaceholder => {
                Some(self.render_idlt_placeholder_modal(palette, cx).into_any_element())
            }
            ActiveModal::Help => Some(self.render_help_modal(palette, cx).into_any_element()),
            ActiveModal::About => Some(self.render_about_modal(palette, cx).into_any_element()),
        }
    }

    fn render_options_modal(
        &self,
        tab: OptionsTab,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let draft = &self.draft_config;
        let cpu_count = self.snapshot.system_info.logical_cpus.max(1);

        let tab_body = match tab {
            OptionsTab::Appearance => div()
                .flex()
                .flex_col()
                .gap(sp(12.0))
                .child(option_group_label("Visual Theme (Default: Dark)", palette))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(sp(6.0))
                        .children(ThemeKind::ALL.iter().copied().map(|tk| {
                            let selected = draft.appearance.theme == tk;
                            choice_pill(
                                SharedString::from(format!("theme-{:?}", tk)),
                                tk.label(),
                                selected,
                                false,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.draft_config.appearance.theme = tk;
                                    cx.notify();
                                }),
                            )
                        })),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(option_group_label("UI Scaling (Live Preview)", palette))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(sp(8.0))
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(sp(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.accent)
                                        .child(format!("{}%", draft.appearance.ui_scale_percent)),
                                )
                                .when(draft.appearance.ui_scale_percent != 100, |d| {
                                    d.child(
                                        Button::new("scale-reset-100")
                                            .ghost()
                                            .xsmall()
                                            .label("Reset 100%")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.draft_config.appearance.ui_scale_percent = 100;
                                                Self::apply_ui_scale(100, window, cx);
                                                this.scale_slider.update(cx, |st, cx| {
                                                    st.set_value(100.0, window, cx);
                                                });
                                                cx.notify();
                                            })),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(6.0))
                        .px(sp(4.0))
                        .py(sp(4.0))
                        .child(Slider::new(&self.scale_slider).horizontal())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .font_family("Consolas")
                                .text_size(sp(10.5))
                                .text_color(palette.text_muted)
                                .child("60%")
                                .child("80%")
                                .child("100%")
                                .child("125%")
                                .child("150%"),
                        ),
                )
                .child(toggle_row(
                    "opt-gridlines",
                    "Display grid lines in table views",
                    draft.appearance.show_grid_lines,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.appearance.show_grid_lines =
                            !this.draft_config.appearance.show_grid_lines;
                        cx.notify();
                    }),
                ))
                .into_any_element(),

            OptionsTab::General => div()
                .flex()
                .flex_col()
                .gap(sp(8.0))
                .child(option_group_label("General Latency Measuring Method", palette))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(5.0))
                        .children(
                            [
                                MeasuringMethod::None,
                                MeasuringMethod::InterruptToDpc,
                                MeasuringMethod::InterruptToUserProcess,
                                MeasuringMethod::KernelTimer,
                            ]
                            .into_iter()
                            .map(|m| {
                                let disabled = m.requires_kernel_driver();
                                let selected = draft.general.measuring_method == m;
                                choice_pill(
                                    SharedString::from(format!("method-{:?}", m)),
                                    if disabled {
                                        "Interrupt to DPC latency  [Requires Kernel Driver]"
                                    } else {
                                        m.label()
                                    },
                                    selected,
                                    disabled,
                                    palette,
                                    cx.listener(move |this, _, _, cx| {
                                        if !disabled {
                                            this.draft_config.general.measuring_method = m;
                                            cx.notify();
                                        }
                                    }),
                                )
                            }),
                        ),
                )
                .child(option_group_label("Behavior & Diagnostics", palette))
                .child(toggle_row(
                    "opt-startup-info",
                    "Retrieve driver and process information already at startup",
                    draft.general.retrieve_info_at_startup,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.general.retrieve_info_at_startup =
                            !this.draft_config.general.retrieve_info_at_startup;
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-dpc-isr",
                    "Retrieve reported DPC and ISR information from the operating system",
                    draft.general.retrieve_dpc_isr_info,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.general.retrieve_dpc_isr_info =
                            !this.draft_config.general.retrieve_dpc_isr_info;
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-sort-drv",
                    "Automatically sort driver view on highest execution column",
                    draft.general.auto_sort_drivers,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.general.auto_sort_drivers =
                            !this.draft_config.general.auto_sort_drivers;
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-sort-proc",
                    "Automatically sort process view on highest hard pagefaults",
                    draft.general.auto_sort_processes,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.general.auto_sort_processes =
                            !this.draft_config.general.auto_sort_processes;
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-autostart",
                    "Automatically start analysis at startup",
                    draft.general.auto_start_analysis,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.general.auto_start_analysis =
                            !this.draft_config.general.auto_start_analysis;
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-auto-timeline",
                    "Auto-start live spike timeline when monitoring starts",
                    draft.general.auto_start_live_timeline,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.general.auto_start_live_timeline =
                            !this.draft_config.general.auto_start_live_timeline;
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-stop-lost",
                    "Stop monitor when ETW event buffers are lost",
                    draft.general.stop_on_lost_buffers,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.general.stop_on_lost_buffers =
                            !this.draft_config.general.stop_on_lost_buffers;
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-cpu-sanity",
                    "Perform CPU speed sanity check",
                    draft.general.perform_cpu_speed_check,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.general.perform_cpu_speed_check =
                            !this.draft_config.general.perform_cpu_speed_check;
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-smi-placeholder",
                    "Measure SMIs and CPU stalls",
                    false,
                    Some("Requires Kernel Driver"),
                    palette,
                    cx.listener(|_, _, _, _| {}),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(8.0))
                        .pt(sp(4.0))
                        .child(
                            div()
                                .text_size(sp(12.0))
                                .text_color(palette.text_secondary)
                                .child("Probe mode:"),
                        )
                        .child(choice_pill(
                            "mode-any",
                            MeasuringMode::RunOnceAnywhere.label(),
                            draft.general.measuring_mode == MeasuringMode::RunOnceAnywhere,
                            false,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.draft_config.general.measuring_mode =
                                    MeasuringMode::RunOnceAnywhere;
                                cx.notify();
                            }),
                        ))
                        .child(choice_pill(
                            "mode-strict",
                            MeasuringMode::RunOnEachCpuStrict.label(),
                            draft.general.measuring_mode == MeasuringMode::RunOnEachCpuStrict,
                            false,
                            palette,
                            cx.listener(|this, _, _, cx| {
                                this.draft_config.general.measuring_mode =
                                    MeasuringMode::RunOnEachCpuStrict;
                                cx.notify();
                            }),
                        )),
                )
                .into_any_element(),

            OptionsTab::Etw => div()
                .flex()
                .flex_col()
                .gap(sp(10.0))
                .child(option_group_label(
                    "ETW Private System Logger Buffer Tuning",
                    palette,
                ))
                .child(stepper_row(
                    "etw-max-file",
                    "Maximum ETW file size (MB)",
                    draft.etw.max_file_size_mb as u64,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.etw.max_file_size_mb =
                            this.draft_config.etw.max_file_size_mb.saturating_sub(8).max(8);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.etw.max_file_size_mb =
                            (this.draft_config.etw.max_file_size_mb + 8).min(512);
                        cx.notify();
                    }),
                ))
                .child(stepper_row(
                    "etw-min-buf",
                    "Minimum ETW buffers",
                    draft.etw.min_buffers as u64,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.etw.min_buffers =
                            this.draft_config.etw.min_buffers.saturating_sub(4).max(4);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.etw.min_buffers =
                            (this.draft_config.etw.min_buffers + 4).min(256);
                        cx.notify();
                    }),
                ))
                .child(stepper_row(
                    "etw-max-buf",
                    "Maximum ETW buffers",
                    draft.etw.max_buffers as u64,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.etw.max_buffers =
                            this.draft_config.etw.max_buffers.saturating_sub(8).max(8);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.etw.max_buffers =
                            (this.draft_config.etw.max_buffers + 8).min(512);
                        cx.notify();
                    }),
                ))
                .child(stepper_row(
                    "etw-buf-kb",
                    "ETW buffer size (KB)",
                    draft.etw.buffer_size_kb as u64,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.etw.buffer_size_kb =
                            this.draft_config.etw.buffer_size_kb.saturating_sub(8).max(8);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.etw.buffer_size_kb =
                            (this.draft_config.etw.buffer_size_kb + 8).min(512);
                        cx.notify();
                    }),
                ))
                .into_any_element(),

            OptionsTab::Cpus => div()
                .flex()
                .flex_col()
                .gap(sp(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(option_group_label(
                            &format!("Logical CPUs to Monitor ({cpu_count} detected)"),
                            palette,
                        ))
                        .child(
                            div()
                                .flex()
                                .gap(sp(6.0))
                                .child(
                                    Button::new("cpu-sel-all")
                                        .secondary()
                                        .xsmall()
                                        .label("Select all")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.draft_config.cpus.select_all();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("cpu-unsel-all")
                                        .secondary()
                                        .xsmall()
                                        .label("Unselect all")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.draft_config.cpus.unselect_all(cpu_count);
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(sp(6.0))
                        .children((0..cpu_count).map(|idx| {
                            let checked = draft.cpus.is_monitored(idx);
                            choice_pill(
                                SharedString::from(format!("opt-cpu-{idx}")),
                                format!("CPU {idx}"),
                                checked,
                                false,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    let cur = this.draft_config.cpus.is_monitored(idx);
                                    this.draft_config.cpus.set_monitored(idx, !cur);
                                    cx.notify();
                                }),
                            )
                        })),
                )
                .into_any_element(),

            OptionsTab::Monitor => div()
                .flex()
                .flex_col()
                .gap(sp(10.0))
                .child(option_group_label("Event Monitor Settings", palette))
                .child(toggle_row(
                    "opt-mon-enable",
                    "Enable live event monitor (off by default to preserve hard pagefault objectivity)",
                    draft.monitor.enabled,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.monitor.enabled = !this.draft_config.monitor.enabled;
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-mon-dpc",
                    "Record DPC events",
                    draft.monitor.record_dpcs,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.monitor.record_dpcs =
                            !this.draft_config.monitor.record_dpcs;
                        cx.notify();
                    }),
                ))
                .child(stepper_row(
                    "opt-mon-dpc-us",
                    "Minimum DPC execution time (µs)",
                    draft.monitor.min_dpc_us,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.monitor.min_dpc_us =
                            this.draft_config.monitor.min_dpc_us.saturating_sub(25);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.monitor.min_dpc_us =
                            (this.draft_config.monitor.min_dpc_us + 25).min(10_000);
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-mon-isr",
                    "Record ISR events",
                    draft.monitor.record_isrs,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.monitor.record_isrs =
                            !this.draft_config.monitor.record_isrs;
                        cx.notify();
                    }),
                ))
                .child(stepper_row(
                    "opt-mon-isr-us",
                    "Minimum ISR execution time (µs)",
                    draft.monitor.min_isr_us,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.monitor.min_isr_us =
                            this.draft_config.monitor.min_isr_us.saturating_sub(25);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.monitor.min_isr_us =
                            (this.draft_config.monitor.min_isr_us + 25).min(10_000);
                        cx.notify();
                    }),
                ))
                .child(toggle_row(
                    "opt-mon-hpf",
                    "Record hard pagefault events",
                    draft.monitor.record_hard_pagefaults,
                    None,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.monitor.record_hard_pagefaults =
                            !this.draft_config.monitor.record_hard_pagefaults;
                        cx.notify();
                    }),
                ))
                .into_any_element(),
        };

        modal_backdrop(
            "Options",
            sp(660.0),
            palette,
            cx.listener(|this, _, window, cx| {
                this.cancel_options(window, cx);
            }),
            div()
                .flex()
                .flex_col()
                .gap(sp(12.0))
                .child(
                    div()
                        .flex()
                        .gap(sp(4.0))
                        .p(sp(3.0))
                        .rounded(sp(7.0))
                        .bg(palette.bg_canvas)
                        .border_1()
                        .border_color(palette.border_subtle)
                        .children(OptionsTab::ALL.iter().copied().map(|t| {
                            let active = t == tab;
                            div()
                                .id(SharedString::from(format!("opt-tab-{:?}", t)))
                                .px(sp(12.0))
                                .py(sp(5.0))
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
                                } else {
                                    palette.text_secondary
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.active_modal = ActiveModal::Options(t);
                                    cx.notify();
                                }))
                                .child(t.label())
                        })),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(sp(410.0))
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(scrollable_panel(
                            "scroll-options",
                            &self.options_scroll,
                            div().pl(sp(2.0)).pr(sp(18.0)).pb(sp(8.0)).child(tab_body),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pt(sp(8.0))
                        .border_t_1()
                        .border_color(palette.border_subtle)
                        .child(
                            Button::new("opt-defaults")
                                .ghost()
                                .xsmall()
                                .label("Restore Defaults")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.draft_config = AppConfig::default();
                                    let def_scale = this.draft_config.appearance.ui_scale_percent;
                                    Self::apply_ui_scale(def_scale, window, cx);
                                    this.scale_slider.update(cx, |st, cx| {
                                        st.set_value(def_scale as f32, window, cx);
                                    });
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(sp(6.0))
                                .child(
                                    Button::new("opt-cancel")
                                        .secondary()
                                        .xsmall()
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel_options(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("opt-apply")
                                        .secondary()
                                        .xsmall()
                                        .label("Apply")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.apply_draft_options(false, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("opt-ok")
                                        .primary()
                                        .xsmall()
                                        .label("OK")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.apply_draft_options(true, window, cx);
                                        })),
                                ),
                        ),
                ),
        )
    }

    fn render_filter_modal(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        modal_backdrop(
            "Edit Display Filter",
            sp(500.0),
            palette,
            cx.listener(|this, _, _, cx| {
                this.active_modal = ActiveModal::None;
                cx.notify();
            }),
            div()
                .flex()
                .flex_col()
                .gap(sp(10.0))
                .child(
                    div()
                        .text_size(sp(12.0))
                        .text_color(palette.text_secondary)
                        .child("Filter Drivers, Processes, and Monitor views using comma- or semicolon-separated terms (case-insensitive)."),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(4.0))
                        .child(option_group_label(
                            "Inclusion Filter (only display items containing...)",
                            palette,
                        ))
                        .child(Input::new(&self.filter_include_input).cleanable(true).small()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(4.0))
                        .child(option_group_label(
                            "Exclusion Filter (do not display items containing...)",
                            palette,
                        ))
                        .child(Input::new(&self.filter_exclude_input).cleanable(true).small()),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(sp(6.0))
                        .pt(sp(6.0))
                        .child(
                            Button::new("flt-clear")
                                .ghost()
                                .xsmall()
                                .label("Clear")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.config.filter.clear();
                                    this.draft_config.filter.clear();
                                    this.filter_include_input
                                        .update(cx, |st, cx| st.set_value("", window, cx));
                                    this.filter_exclude_input
                                        .update(cx, |st, cx| st.set_value("", window, cx));
                                    this.save_config();
                                    this.active_modal = ActiveModal::None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("flt-cancel")
                                .secondary()
                                .xsmall()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_modal = ActiveModal::None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("flt-apply")
                                .primary()
                                .xsmall()
                                .label("Apply Filter")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.config.filter.include =
                                        this.filter_include_input.read(cx).value().to_string();
                                    this.config.filter.exclude =
                                        this.filter_exclude_input.read(cx).value().to_string();
                                    this.save_config();
                                    this.active_modal = ActiveModal::None;
                                    this.toast_message = Some("Display filter updated.".into());
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    fn render_idlt_placeholder_modal(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        modal_backdrop(
            "In-Depth Latency Tests (Placeholder)",
            sp(520.0),
            palette,
            cx.listener(|this, _, _, cx| {
                this.active_modal = ActiveModal::None;
                cx.notify();
            }),
            div()
                .flex()
                .flex_col()
                .gap(sp(10.0))
                .child(
                    div()
                        .px(sp(10.0))
                        .py(sp(8.0))
                        .rounded(sp(6.0))
                        .bg(palette.warn_soft)
                        .border_1()
                        .border_color(palette.warn)
                        .text_size(sp(12.0))
                        .text_color(palette.text_primary)
                        .child("Kernel Driver Out of Scope — Placeholder Feature"),
                )
                .child(
                    div()
                        .text_size(sp(12.5))
                        .text_color(palette.text_secondary)
                        .child(Ring0Capability::InDepthIrqlTightLoopTests.placeholder_reason()),
                )
                .child(
                    div()
                        .text_size(sp(12.0))
                        .text_color(palette.text_muted)
                        .child("The LatencyProbeBackend trait already defines the hook for a future signed Rust kernel driver. All standard ETW ISR/DPC/Hard Pagefault and user-mode interrupt-to-process latency monitoring works without a driver."),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(
                            Button::new("idlt-ok")
                                .primary()
                                .xsmall()
                                .label("Got it")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_modal = ActiveModal::None;
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    fn render_help_modal(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        modal_backdrop(
            "LatencyMon-RS Documentation",
            sp(560.0),
            palette,
            cx.listener(|this, _, _, cx| {
                this.active_modal = ActiveModal::None;
                cx.notify();
            }),
            div()
                .flex()
                .flex_col()
                .gap(sp(8.0))
                .text_size(sp(12.0))
                .text_color(palette.text_secondary)
                .child("• Interrupt to User Process Latency: Total time from timer/hardware signal through kernel scheduling until a high-priority user thread wakes up. Values under 500 µs are ideal for real-time audio.")
                .child("• ISRs (Interrupt Service Routines): High-priority kernel routines triggered immediately by hardware. Spikes above 500–1000 µs indicate misbehaving drivers or IRQ sharing.")
                .child("• DPCs (Deferred Procedure Calls): Follow-up kernel routines queued by ISRs. The #1 cause of audio clicks, pops, and micro-stutters on Windows.")
                .child("• Hard Pagefaults: Memory accesses resolved from SSD/HDD rather than RAM, blocking execution threads.")
                .child("• Shortcuts: Ctrl+M (Start), Ctrl+S (Stop), Ctrl+, (Options), F1 (Help), Esc (Close modal).")
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .pt(sp(6.0))
                        .child(
                            Button::new("help-close")
                                .primary()
                                .xsmall()
                                .label("Close")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_modal = ActiveModal::None;
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    fn render_about_modal(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        modal_backdrop(
            "About LatencyMon-RS",
            sp(460.0),
            palette,
            cx.listener(|this, _, _, cx| {
                this.active_modal = ActiveModal::None;
                cx.notify();
            }),
            div()
                .flex()
                .flex_col()
                .gap(sp(8.0))
                .child(
                    div()
                        .text_size(sp(15.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.text_primary)
                        .child("LatencyMon-RS v0.1.0"),
                )
                .child(
                    div()
                        .text_size(sp(12.0))
                        .text_color(palette.text_secondary)
                        .child("Clean-room portable Rust + GPUI reimplementation of Windows real-time audio & DPC/ISR latency diagnostics."),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(sp(11.0))
                        .text_color(palette.text_muted)
                        .child(format!(
                            "Portable data dir: {}\nBackend: {}",
                            self.paths.data_dir().display(),
                            self.snapshot.backend.label()
                        )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .pt(sp(6.0))
                        .child(
                            Button::new("about-close")
                                .primary()
                                .xsmall()
                                .label("Close")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.active_modal = ActiveModal::None;
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    fn render_row_context_menu(
        &self,
        menu: &RowContextMenu,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let copy_line = menu.copy_line.clone();
        let file_path_exp = menu.file_path.clone();
        let file_path_props = menu.file_path.clone();
        let has_path = !menu.file_path.trim().is_empty();

        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.row_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.row_menu = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(menu.position.x)
                    .top(menu.position.y)
                    .w(sp(236.0))
                    .py(sp(5.0))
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
                    .child(
                        div()
                            .px(sp(10.0))
                            .py(sp(3.0))
                            .font_family("Consolas")
                            .text_size(sp(10.5))
                            .text_color(palette.text_muted)
                            .truncate()
                            .child(menu.label.clone()),
                    )
                    .child(menu_divider(palette))
                    .child(self.menu_item(
                        "ctx-copy",
                        "Copy row",
                        "",
                        true,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_line.clone()));
                            this.row_menu = None;
                            this.toast_message = Some("Copied row to clipboard.".into());
                            cx.notify();
                        }),
                    ))
                    .child(self.menu_item(
                        "ctx-explorer",
                        "Open file location in Explorer",
                        "",
                        has_path,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            open_in_explorer(&file_path_exp);
                            this.row_menu = None;
                            cx.notify();
                        }),
                    ))
                    .child(self.menu_item(
                        "ctx-props",
                        "Inspect file properties",
                        "",
                        has_path,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            show_file_properties(&file_path_props);
                            this.row_menu = None;
                            cx.notify();
                        }),
                    )),
            )
    }
}

impl Render for LatencyMonShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette();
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
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .child(match self.active_tab {
                        ActiveTab::Main => self.render_main_tab(palette, cx).into_any_element(),
                        ActiveTab::Stats => self.render_stats_tab(palette, cx).into_any_element(),
                        ActiveTab::Processes => {
                            self.render_processes_tab(palette, cx).into_any_element()
                        }
                        ActiveTab::Drivers => {
                            self.render_drivers_tab(palette, cx).into_any_element()
                        }
                        ActiveTab::Cpus => self.render_cpus_tab(palette, cx).into_any_element(),
                        ActiveTab::Monitor => {
                            self.render_monitor_tab(palette, cx).into_any_element()
                        }
                    }),
            )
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

/// Wraps any content in a constrained flex box with an always-visible, click-and-drag
/// vertical scrollbar whenever the content overflows vertically.
fn scrollable_panel(
    id: &'static str,
    handle: &ScrollHandle,
    content: impl IntoElement,
) -> impl IntoElement {
    div()
        .relative()
        .size_full()
        .flex_1()
        .min_h_0()
        .child(
            div()
                .id(id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(handle)
                .child(content),
        )
        .child(
            Scrollbar::vertical(handle)
                .id(SharedString::from(format!("{id}-scrollbar")))
                .mode(ScrollbarMode::Always),
        )
}

fn sort_hdr(
    id: &'static str,
    label: &'static str,
    width: Rems,
    active: bool,
    desc: bool,
    palette: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let arrow = if active {
        if desc { " ▼" } else { " ▲" }
    } else {
        ""
    };
    div()
        .id(id)
        .w(width)
        .pr(sp(6.0))
        .cursor_pointer()
        .text_color(if active {
            palette.text_primary
        } else {
            palette.text_secondary
        })
        .hover(|s| s.text_color(palette.text_primary))
        .on_click(on_click)
        .truncate()
        .child(format!("{label}{arrow}"))
}

fn kpi_card(label: &'static str, value: String, palette: Palette) -> impl IntoElement {
    div()
        .flex_1()
        .px(sp(10.0))
        .py(sp(8.0))
        .rounded(sp(8.0))
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .flex()
        .flex_col()
        .gap(sp(2.0))
        .child(
            div()
                .text_size(sp(10.5))
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(
            div()
                .font_family("Consolas")
                .text_size(sp(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child(value),
        )
}

fn empty_table_state(msg: &'static str, palette: Palette) -> impl IntoElement {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .p(sp(28.0))
        .text_size(sp(12.5))
        .text_color(palette.text_muted)
        .child(msg)
}

fn menu_section_label(label: &'static str, palette: Palette) -> impl IntoElement {
    div()
        .px(sp(12.0))
        .py(sp(2.0))
        .text_size(sp(10.0))
        .font_weight(FontWeight::BOLD)
        .text_color(palette.text_muted)
        .child(label)
}

fn menu_divider(palette: Palette) -> impl IntoElement {
    div()
        .my(sp(4.0))
        .mx(sp(8.0))
        .h(sp(1.0))
        .bg(palette.border_subtle)
}

fn option_group_label(label: &str, palette: Palette) -> impl IntoElement {
    div()
        .text_size(sp(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text_secondary)
        .child(label.to_string())
}

fn choice_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    disabled: bool,
    palette: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    div()
        .id(id.into())
        .px(sp(10.0))
        .py(sp(5.0))
        .rounded(sp(6.0))
        .border_1()
        .border_color(if selected {
            palette.accent
        } else {
            palette.border_subtle
        })
        .bg(if selected {
            palette.accent_soft
        } else {
            palette.bg_surface
        })
        .text_size(sp(12.0))
        .text_color(if disabled {
            palette.text_muted
        } else if selected {
            palette.text_primary
        } else {
            palette.text_secondary
        })
        .when(disabled, |d| d.opacity(0.55))
        .when(!disabled, |d| d.cursor_pointer().on_click(on_click))
        .child(label)
}

fn toggle_row(
    id: &'static str,
    label: &'static str,
    checked: bool,
    placeholder_badge: Option<&'static str>,
    palette: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let disabled = placeholder_badge.is_some();
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .gap(sp(10.0))
        .px(sp(8.0))
        .py(sp(5.0))
        .rounded(sp(6.0))
        .when(disabled, |d| d.opacity(0.55))
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(palette.bg_row_hover))
                .on_click(on_click)
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(sp(8.0))
                .child(
                    div()
                        .size(sp(15.0))
                        .rounded(sp(4.0))
                        .border_1()
                        .border_color(if checked {
                            palette.accent
                        } else {
                            palette.border_strong
                        })
                        .bg(if checked {
                            palette.accent
                        } else {
                            palette.bg_track
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(checked, |d| {
                            d.child(
                                Icon::new(IconName::Check)
                                    .size(sp(11.0))
                                    .text_color(rgb(0xffffff)),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(sp(12.0))
                        .text_color(palette.text_primary)
                        .child(label),
                ),
        )
        .when_some(placeholder_badge, |d, badge| {
            d.child(
                div()
                    .px(sp(6.0))
                    .py(sp(1.5))
                    .rounded(sp(4.0))
                    .bg(palette.warn_soft)
                    .border_1()
                    .border_color(palette.warn)
                    .text_size(sp(10.0))
                    .text_color(palette.warn)
                    .child(badge),
            )
        })
}

fn stepper_row(
    id: &'static str,
    label: &'static str,
    value: u64,
    palette: Palette,
    on_dec: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_inc: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .px(sp(8.0))
        .py(sp(5.0))
        .rounded(sp(6.0))
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .child(
            div()
                .text_size(sp(12.0))
                .text_color(palette.text_primary)
                .child(label),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(sp(6.0))
                .child(
                    Button::new(SharedString::from(format!("{id}-dec")))
                        .secondary()
                        .xsmall()
                        .label("-")
                        .on_click(on_dec),
                )
                .child(
                    div()
                        .w(sp(64.0))
                        .text_center()
                        .font_family("Consolas")
                        .text_size(sp(12.0))
                        .text_color(palette.text_primary)
                        .child(value.to_string()),
                )
                .child(
                    Button::new(SharedString::from(format!("{id}-inc")))
                        .secondary()
                        .xsmall()
                        .label("+")
                        .on_click(on_inc),
                ),
        )
}

fn modal_backdrop(
    title: &'static str,
    width: Rems,
    palette: Palette,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    body: impl IntoElement,
) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .bg(rgba(0x00000088))
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(width)
                .max_w(relative(0.92))
                .max_h(relative(0.90))
                .p(sp(16.0))
                .rounded(sp(10.0))
                .bg(palette.bg_elevated)
                .border_1()
                .border_color(palette.border_strong)
                .shadow_2xl()
                .occlude()
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .flex()
                .flex_col()
                .gap(sp(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pb(sp(8.0))
                        .border_b_1()
                        .border_color(palette.border_subtle)
                        .child(
                            div()
                                .text_size(sp(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child(title),
                        )
                        .child(
                            Button::new("modal-close-x")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .on_click(on_close),
                        ),
                )
                .child(body),
        )
}
