use super::components::{
    clamp_context_menu_pos, empty_table_state, kpi_card, scrollable_panel, sort_hdr, sp,
};
use super::{
    ActiveTab, CpuSortCol, DriverSortCol, LatencyMonShell, ProcessSortCol, RowContextMenu,
};
use crate::theme::Palette;
use crate::widgets::{
    MeterBarSpec, render_cpu_heat_grid, render_latency_meter_bar, render_spike_timeline,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use latencymon_core::report::render_stats_report;
use latencymon_core::VerdictLevel;
use latencymon_probe::Ring0Capability;

impl LatencyMonShell {
    pub(super) fn render_main_tab(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
        } else if !snap.highest_hpf_process.is_empty()
            && snap.highest_hpf_process != snap.hardest_hit_process
        {
            format!(
                "Peak: {} | Total: {} | Hardest hit: {} ({} faults)",
                snap.highest_hpf_process,
                snap.total_hard_pagefaults,
                snap.hardest_hit_process,
                snap.hardest_hit_process_count
            )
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
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.app_menu_open = false;
                                    this.row_menu = Some(RowContextMenu {
                                        position: clamp_context_menu_pos(ev.position, window),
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
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.app_menu_open = false;
                                    this.row_menu = Some(RowContextMenu {
                                        position: clamp_context_menu_pos(ev.position, window),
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
                                        img(ImageSource::Render(render_img))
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

    pub(super) fn render_stats_tab(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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

    pub(super) fn render_drivers_tab(
        &mut self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let indices = self.cached_driver_indices(cx);
        let total_rows = indices.len();
        let (col, desc) = self.driver_sort;
        let show_grid = self.config.appearance.show_grid_lines;
        let snap = self.snapshot.clone();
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
                                            let d = &snap.drivers[indices[idx]];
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
                                                            let pos = clamp_context_menu_pos(
                                                                ev.position,
                                                                window,
                                                            );
                                                            ent.update(cx, |this, cx| {
                                                                this.row_menu =
                                                                    Some(RowContextMenu {
                                                                        position: pos,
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

    pub(super) fn render_processes_tab(
        &mut self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let indices = self.cached_process_indices(cx);
        let total_rows = indices.len();
        let (col, desc) = self.process_sort;
        let show_grid = self.config.appearance.show_grid_lines;
        let snap = self.snapshot.clone();
        let icons_map = self.process_icons.clone();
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
                                            let p = &snap.processes[indices[idx]];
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
                                                            let pos = clamp_context_menu_pos(
                                                                ev.position,
                                                                window,
                                                            );
                                                            ent.update(cx, |this, cx| {
                                                                this.row_menu =
                                                                    Some(RowContextMenu {
                                                                        position: pos,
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

    pub(super) fn render_cpus_tab(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let cpus = self.sorted_cpus();
        let (col, desc) = self.cpu_sort;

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

    pub(super) fn render_monitor_tab(
        &mut self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let enabled = self.config.monitor.enabled;
        let indices = self.cached_monitor_indices(cx);
        let total = indices.len();
        let events_arc = self.snapshot.monitor_events.clone();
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
                                            "Live Event Monitor Recording: Enabled ({} / {} events)",
                                            total,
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
                                                let ev = &events_arc[indices[idx]];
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
                                this.spawn_inventory_refresh(false, cx);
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
}
