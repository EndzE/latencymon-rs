use super::components::{
    choice_pill, menu_divider, modal_backdrop, option_group_label, scrollable_panel, sp,
    stepper_row, toggle_row,
};
use super::{ActiveModal, LatencyMonShell, OptionsTab, RowContextMenu};
use crate::theme::Palette;
use crate::win32_helpers::{open_in_explorer, show_file_properties};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::slider::Slider;
use gpui_kit::component::Sizable;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use latencymon_core::{AppConfig, MeasuringMethod, MeasuringMode, ThemeKind};
use latencymon_probe::Ring0Capability;

impl LatencyMonShell {
    pub(super) fn render_modal_overlay(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match self.active_modal {
            ActiveModal::None => None,
            ActiveModal::Options(tab) => {
                Some(self.render_options_modal(tab, palette, cx).into_any_element())
            }
            ActiveModal::DisplayFilter => {
                Some(self.render_filter_modal(palette, cx).into_any_element())
            }
            ActiveModal::InDepthTestsPlaceholder => Some(
                self.render_idlt_placeholder_modal(palette, cx)
                    .into_any_element(),
            ),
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
        let cpu_count = self.snapshot.cpus.len().max(1) as u32;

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
                .child(stepper_row(
                    "opt-probe-interval",
                    "Active probe sampling interval (ms)",
                    draft.general.measuring_interval_ms as u64,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        let cur = this.draft_config.general.measuring_interval_ms;
                        let step = if cur <= 10 { 1 } else if cur <= 50 { 5 } else { 10 };
                        this.draft_config.general.measuring_interval_ms =
                            cur.saturating_sub(step).max(1);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| {
                        let cur = this.draft_config.general.measuring_interval_ms;
                        let step = if cur < 10 { 1 } else if cur < 50 { 5 } else { 10 };
                        this.draft_config.general.measuring_interval_ms = (cur + step).min(1000);
                        cx.notify();
                    }),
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
                    "ETW Private System Logger Buffer Tuning (In-Memory Real-Time)",
                    palette,
                ))
                .child(
                    div()
                        .text_size(sp(11.5))
                        .text_color(palette.text_muted)
                        .child("Note: When 'Interrupt to user process latency' is active, LatencyMon-RS raises the runtime floor to at least 64 KB x 32..128 buffers to prevent dropped scheduler events."),
                )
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
                        let next = (this.draft_config.etw.min_buffers + 4).min(512);
                        this.draft_config.etw.min_buffers = next;
                        if this.draft_config.etw.max_buffers < next {
                            this.draft_config.etw.max_buffers = next;
                        }
                        cx.notify();
                    }),
                ))
                .child(stepper_row(
                    "etw-max-buf",
                    "Maximum ETW buffers",
                    draft.etw.max_buffers as u64,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        let min_allowed = this.draft_config.etw.min_buffers.max(8);
                        this.draft_config.etw.max_buffers =
                            this.draft_config.etw.max_buffers.saturating_sub(8).max(min_allowed);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.etw.max_buffers =
                            (this.draft_config.etw.max_buffers + 8).min(1024);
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
                            (this.draft_config.etw.buffer_size_kb + 8).min(1024);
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
                        .children(self.snapshot.cpus.iter().map(|cpu| {
                            let idx = cpu.cpu_index;
                            let checked = draft.cpus.is_monitored(idx);
                            let badge = cpu.efficiency.badge();
                            let label = if badge.is_empty() {
                                format!("CPU {idx}")
                            } else {
                                format!("CPU {idx} ({badge})")
                            };
                            choice_pill(
                                SharedString::from(format!("opt-cpu-{idx}")),
                                label,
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
                .child(stepper_row(
                    "opt-mon-max-events",
                    "Maximum retained monitor events",
                    draft.monitor.max_events as u64,
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.monitor.max_events = this
                            .draft_config
                            .monitor
                            .max_events
                            .saturating_sub(25_000)
                            .max(10_000);
                        cx.notify();
                    }),
                    cx.listener(|this, _, _, cx| {
                        this.draft_config.monitor.max_events =
                            (this.draft_config.monitor.max_events + 25_000).min(500_000);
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
                                    // Preserve window geometry and Display Filter (edited outside Options).
                                    let prev_w = this.draft_config.appearance.window_width;
                                    let prev_h = this.draft_config.appearance.window_height;
                                    let prev_max = this.draft_config.appearance.window_maximized;
                                    let prev_filter = this.draft_config.filter.clone();

                                    this.draft_config = AppConfig::default();
                                    this.draft_config.appearance.window_width = prev_w;
                                    this.draft_config.appearance.window_height = prev_h;
                                    this.draft_config.appearance.window_maximized = prev_max;
                                    this.draft_config.filter = prev_filter;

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
                        .child(concat!("LatencyMon-RS v", env!("CARGO_PKG_VERSION"))),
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

    pub(super) fn render_row_context_menu(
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
