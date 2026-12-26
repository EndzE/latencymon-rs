use crate::theme::Palette;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use latencymon_core::{CpuRow, TimelinePoint};
use std::cell::Cell;
use std::rc::Rc;

#[inline]
fn sp(px_at_100: f32) -> Rems {
    rems(px_at_100 / 16.0)
}

pub struct MeterBarSpec<'a> {
    pub title: &'a str,
    pub subtitle: String,
    pub value_us: f64,
    pub max_scale_us: f64,
    pub peak_marker_us: Option<f64>,
    pub placeholder_badge: Option<&'a str>,
}

/// Custom GPU-painted horizontal gradient latency meter bar (green -> lime -> amber -> orange -> red)
/// with recessed dark track, microsecond threshold ticks, and optional peak-hold indicator.
pub fn render_latency_meter_bar(spec: MeterBarSpec<'_>, palette: Palette) -> impl IntoElement {
    let is_placeholder = spec.placeholder_badge.is_some();
    let ratio = if spec.max_scale_us > 0.0 {
        (spec.value_us / spec.max_scale_us).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let peak_ratio = spec
        .peak_marker_us
        .filter(|&v| v > 0.0 && spec.max_scale_us > 0.0)
        .map(|v| (v / spec.max_scale_us).clamp(0.0, 1.0) as f32);

    let value_color = if is_placeholder {
        palette.text_muted
    } else if spec.value_us <= 0.0 {
        palette.text_secondary
    } else {
        palette.severity_color(spec.value_us, 500.0, 1000.0, 2000.0)
    };

    let readout = if is_placeholder {
        "—".to_string()
    } else if spec.value_us >= 1000.0 {
        format!("{:.3} ms ({:.0} µs)", spec.value_us / 1000.0, spec.value_us)
    } else {
        format!("{:.1} µs", spec.value_us)
    };

    let track_bg = palette.bg_track;
    let border_col = palette.border_subtle;
    let tick_col = if palette.is_dark {
        rgba(0xffffff22)
    } else {
        rgba(0x0000001e)
    };

    div()
        .flex()
        .flex_col()
        .gap(sp(5.0))
        .px(sp(12.0))
        .py(sp(9.0))
        .rounded(sp(8.0))
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .when(is_placeholder, |d| d.opacity(0.68))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(sp(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(8.0))
                        .child(
                            div()
                                .text_size(sp(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child(spec.title.to_string()),
                        )
                        .when_some(spec.placeholder_badge, |d, badge| {
                            d.child(
                                div()
                                    .px(sp(6.0))
                                    .py(sp(1.5))
                                    .rounded(sp(4.0))
                                    .bg(palette.warn_soft)
                                    .border_1()
                                    .border_color(palette.warn)
                                    .text_size(sp(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.warn)
                                    .child(badge.to_string()),
                            )
                        }),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(sp(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(value_color)
                        .child(readout),
                ),
        )
        // GPU-painted smooth gradient meter bar
        .child(
            div()
                .w_full()
                .h(sp(12.0))
                .rounded(sp(4.0))
                .overflow_hidden()
                .bg(track_bg)
                .border_1()
                .border_color(border_col)
                .child(
                    canvas(
                        move |_, _, _| {},
                        move |bounds, _, window, _| {
                            if bounds.size.width <= px(1.0) || bounds.size.height <= px(1.0) {
                                return;
                            }
                            let w: f32 = bounds.size.width.into();
                            let h: f32 = bounds.size.height.into();
                            let x0: f32 = bounds.origin.x.into();
                            let y0: f32 = bounds.origin.y.into();

                            // Paint smooth multi-segment gradient up to current fill width
                            if !is_placeholder && ratio > 0.001 {
                                let fill_w = (w * ratio).max(2.0);
                                let slices = 48usize;
                                let slice_w = fill_w / slices as f32;
                                for i in 0..slices {
                                    let t = ((i as f32 + 0.5) * slice_w) / w;
                                    let col = meter_gradient_color(t);
                                    let rect = Bounds::new(
                                        point(px(x0 + i as f32 * slice_w), px(y0)),
                                        size(px(slice_w + 0.75), px(h)),
                                    );
                                    window.paint_quad(fill(rect, col));
                                }
                            }

                            // Threshold tick guides at 12.5% (500us), 25% (1000us), 50% (2000us), 75% (3000us)
                            for &frac in &[0.125f32, 0.25, 0.50, 0.75] {
                                let tx = x0 + w * frac;
                                let tick = Bounds::new(point(px(tx), px(y0)), size(px(1.0), px(h)));
                                window.paint_quad(fill(tick, tick_col));
                            }

                            // Peak-hold marker
                            if let Some(pr) = peak_ratio {
                                let px_pos = x0 + (w * pr).min(w - 2.0);
                                let marker =
                                    Bounds::new(point(px(px_pos), px(y0)), size(px(2.0), px(h)));
                                window.paint_quad(fill(marker, rgb(0xffffff)));
                            }
                        },
                    )
                    .size_full(),
                ),
        )
        .when(!spec.subtitle.is_empty(), |d| {
            d.child(
                div()
                    .text_size(sp(11.0))
                    .text_color(palette.text_muted)
                    .truncate()
                    .child(spec.subtitle),
            )
        })
}

fn meter_gradient_color(t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    // 0.00 = #22C55E (green)
    // 0.25 = #84CC16 (lime)
    // 0.50 = #F59E0B (amber)
    // 0.75 = #F97316 (orange)
    // 1.00 = #EF4444 (red)
    let stops: [(f32, (f32, f32, f32)); 5] = [
        (0.00, (0.133, 0.773, 0.369)),
        (0.25, (0.518, 0.800, 0.086)),
        (0.50, (0.961, 0.620, 0.043)),
        (0.75, (0.976, 0.451, 0.086)),
        (1.00, (0.937, 0.267, 0.267)),
    ];
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let f = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
            return Rgba {
                r: c0.0 + (c1.0 - c0.0) * f,
                g: c0.1 + (c1.1 - c0.1) * f,
                b: c0.2 + (c1.2 - c0.2) * f,
                a: 1.0,
            }
            .into();
        }
    }
    rgb(0xef4444).into()
}

/// Custom GPU-painted live scrolling spike timeline chart (60s window) showing
/// active process latency, DPC spikes, and ISR spikes with interactive hover crosshair,
/// tooltip, and Pause / Resume toggle.
pub fn render_spike_timeline(
    points: Vec<TimelinePoint>,
    paused: bool,
    hover_ratio: Option<f32>,
    bounds_slot: Rc<Cell<Option<Bounds<Pixels>>>>,
    on_hover_change: impl Fn(Option<f32>, &mut Window, &mut App) + 'static,
    on_toggle_pause: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    palette: Palette,
) -> impl IntoElement {
    let max_val = points
        .iter()
        .fold(1000.0f64, |acc, p| {
            acc.max(p.latency_us).max(p.max_dpc_us).max(p.max_isr_us)
        })
        .clamp(500.0, 10_000.0);

    let hovered_idx = hover_ratio.and_then(|r| {
        if points.is_empty() {
            None
        } else {
            let idx = ((r.clamp(0.0, 1.0)) * (points.len().saturating_sub(1) as f32)).round()
                as usize;
            Some(idx.min(points.len() - 1))
        }
    });

    let hover_text = hovered_idx
        .and_then(|idx| points.get(idx))
        .map(|p| {
            format!(
                "t={:.1}s | Latency: {:.1} µs | DPC max: {:.1} µs | ISR max: {:.1} µs | HPFs: {}",
                p.elapsed_secs, p.latency_us, p.max_dpc_us, p.max_isr_us, p.hard_pagefaults
            )
        })
        .unwrap_or_else(|| {
            if paused && points.is_empty() {
                "Timeline paused — click Resume to plot live spikes".into()
            } else if points.is_empty() {
                "Waiting for live telemetry — press Start (Ctrl+M) to stream spikes".into()
            } else if let Some(last) = points.last() {
                let prefix = if paused { "Paused" } else { "Latest" };
                format!(
                    "{prefix} ({:.1}s) | Latency: {:.1} µs | DPC max: {:.1} µs | ISR max: {:.1} µs | HPFs: {}",
                    last.elapsed_secs,
                    last.latency_us,
                    last.max_dpc_us,
                    last.max_isr_us,
                    last.hard_pagefaults
                )
            } else {
                String::new()
            }
        });

    let grid_col = palette.border_subtle;
    let lat_col = palette.accent;
    let dpc_col = palette.warn;
    let isr_col = palette.crit;
    let crosshair_col = if palette.is_dark {
        rgba(0xffffff55)
    } else {
        rgba(0x00000044)
    };

    let on_hover_rc = Rc::new(on_hover_change);
    let on_move_cb = on_hover_rc.clone();
    let on_leave_cb = on_hover_rc;
    let bounds_for_move = bounds_slot.clone();
    let bounds_for_paint = bounds_slot;

    div()
        .flex()
        .flex_col()
        .gap(sp(6.0))
        .p(sp(12.0))
        .rounded(sp(8.0))
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(sp(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(10.0))
                        .child(
                            div()
                                .text_size(sp(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Live Spike Timeline (60s Window)"),
                        )
                        .when(paused, |d| {
                            d.child(
                                div()
                                    .px(sp(6.0))
                                    .py(sp(1.0))
                                    .rounded(sp(4.0))
                                    .bg(palette.warn_soft)
                                    .border_1()
                                    .border_color(palette.warn)
                                    .text_size(sp(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.warn)
                                    .child("Paused"),
                            )
                        })
                        .child(legend_dot("Process Latency", lat_col, palette))
                        .child(legend_dot("DPC Spike", dpc_col, palette))
                        .child(legend_dot("ISR Spike", isr_col, palette)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(8.0))
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(sp(11.0))
                                .text_color(if hovered_idx.is_some() {
                                    palette.text_primary
                                } else {
                                    palette.text_secondary
                                })
                                .child(hover_text),
                        )
                        .child(
                            Button::new("btn-timeline-pause")
                                .secondary()
                                .xsmall()
                                .icon(if paused {
                                    IconName::Play
                                } else {
                                    IconName::Square
                                })
                                .label(if paused { "Resume" } else { "Pause" })
                                .tooltip(if paused {
                                    "Resume live spike plotting"
                                } else {
                                    "Pause live spike timeline to inspect spikes"
                                })
                                .on_click(on_toggle_pause),
                        ),
                ),
        )
        .child(
            div()
                .id("spike-timeline-plot")
                .w_full()
                .h(sp(136.0))
                .rounded(sp(6.0))
                .bg(palette.bg_track)
                .border_1()
                .border_color(palette.border_subtle)
                .overflow_hidden()
                .on_mouse_move(move |ev: &MouseMoveEvent, window, cx| {
                    if let Some(b) = bounds_for_move.get() {
                        let w: f32 = b.size.width.into();
                        if w > 1.0 {
                            let x: f32 = (ev.position.x - b.origin.x).into();
                            let y: f32 = (ev.position.y - b.origin.y).into();
                            let h: f32 = b.size.height.into();
                            if x >= 0.0 && x <= w && y >= 0.0 && y <= h {
                                on_move_cb(Some((x / w).clamp(0.0, 1.0)), window, cx);
                            } else {
                                on_move_cb(None, window, cx);
                            }
                        }
                    }
                })
                .on_hover(move |hovered, window, cx| {
                    if !*hovered {
                        on_leave_cb(None, window, cx);
                    }
                })
                .child(
                    canvas(
                        move |_, _, _| {},
                        move |bounds, _, window, _| {
                            bounds_for_paint.set(Some(bounds));
                            let x0: f32 = bounds.origin.x.into();
                            let y0: f32 = bounds.origin.y.into();
                            let w: f32 = bounds.size.width.into();
                            let h: f32 = bounds.size.height.into();
                            if w <= 4.0 || h <= 4.0 {
                                return;
                            }

                            // Horizontal gridlines (25%, 50%, 75%)
                            for &frac in &[0.25f32, 0.50, 0.75] {
                                let gy = y0 + h * frac;
                                window.paint_quad(fill(
                                    Bounds::new(point(px(x0), px(gy)), size(px(w), px(1.0))),
                                    grid_col,
                                ));
                            }

                            if points.len() < 2 {
                                return;
                            }

                            let pad_y = 8.0f32;
                            let usable_h = (h - pad_y * 2.0).max(1.0);
                            let step_x = w / (points.len().saturating_sub(1).max(1)) as f32;

                            let paint_series =
                                |window: &mut Window, color: Hsla, extract: fn(&TimelinePoint) -> f64| {
                                    let mut pb = PathBuilder::stroke(px(1.75));
                                    for (idx, pt) in points.iter().enumerate() {
                                        let px_x = x0 + idx as f32 * step_x;
                                        let norm = (extract(pt) / max_val).clamp(0.0, 1.0) as f32;
                                        let px_y = y0 + h - pad_y - norm * usable_h;
                                        if idx == 0 {
                                            pb.move_to(point(px(px_x), px(px_y)));
                                        } else {
                                            pb.line_to(point(px(px_x), px(px_y)));
                                        }
                                    }
                                    if let Ok(path) = pb.build() {
                                        window.paint_path(path, color);
                                    }
                                };

                            paint_series(window, dpc_col, |p| p.max_dpc_us);
                            paint_series(window, isr_col, |p| p.max_isr_us);
                            paint_series(window, lat_col, |p| p.latency_us);

                            // Interactive hover vertical crosshair & sample dots
                            if let Some(idx) = hovered_idx {
                                let hx = x0 + idx as f32 * step_x;
                                window.paint_quad(fill(
                                    Bounds::new(point(px(hx), px(y0)), size(px(1.0), px(h))),
                                    crosshair_col,
                                ));
                                let pt = &points[idx];
                                for &(val, col) in &[
                                    (pt.max_dpc_us, dpc_col),
                                    (pt.max_isr_us, isr_col),
                                    (pt.latency_us, lat_col),
                                ] {
                                    let norm = (val / max_val).clamp(0.0, 1.0) as f32;
                                    let py = y0 + h - pad_y - norm * usable_h;
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(hx - 3.0), px(py - 3.0)),
                                            size(px(6.0), px(6.0)),
                                        ),
                                        col,
                                    ));
                                }
                            }
                        },
                    )
                    .size_full(),
                ),
        )
}

fn legend_dot(label: &str, color: Hsla, palette: Palette) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(sp(5.0))
        .child(div().size(sp(7.0)).rounded(sp(99.0)).bg(color))
        .child(
            div()
                .text_size(sp(11.0))
                .text_color(palette.text_secondary)
                .child(label.to_string()),
        )
}

/// Per-core real-time heat grid rendered on the CPUs tab to immediately expose Core 0
/// or P-core/E-core interrupt saturation.
pub fn render_cpu_heat_grid(cpus: &[CpuRow], palette: Palette) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(sp(8.0))
        .p(sp(12.0))
        .rounded(sp(8.0))
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border_subtle)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(sp(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child(format!("Logical Processor Heat Grid ({} CPUs)", cpus.len())),
                )
                .child(
                    div()
                        .text_size(sp(11.0))
                        .text_color(palette.text_muted)
                        .child("Color scales with peak ISR/DPC spike & interrupt load"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(sp(6.0))
                .children(cpus.iter().map(|cpu| {
                    let peak = cpu.highest_execution_us();
                    let accent_bar = if !cpu.monitored {
                        palette.text_muted
                    } else if peak > 0.0 {
                        palette.severity_color(peak, 250.0, 1000.0, 2000.0)
                    } else {
                        palette.good
                    };
                    let eff_badge = cpu.efficiency.badge();

                    div()
                        .w(sp(108.0))
                        .px(sp(8.0))
                        .py(sp(6.0))
                        .rounded(sp(6.0))
                        .bg(palette.bg_elevated)
                        .border_1()
                        .border_color(if cpu.monitored {
                            palette.border_subtle
                        } else {
                            palette.border_strong
                        })
                        .when(!cpu.monitored, |d| d.opacity(0.45))
                        .flex()
                        .flex_col()
                        .gap(sp(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(sp(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child(format!("CPU {}", cpu.cpu_index)),
                                )
                                .when(!eff_badge.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .px(sp(4.0))
                                            .rounded(sp(3.0))
                                            .bg(palette.accent_soft)
                                            .text_size(sp(9.5))
                                            .text_color(palette.accent)
                                            .child(eff_badge.to_string()),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(sp(10.5))
                                .text_color(palette.text_secondary)
                                .child(format!("{:.0} µs | {:.1}%", peak, cpu.interrupt_percent)),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(sp(3.0))
                                .rounded(sp(2.0))
                                .bg(palette.bg_track)
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(((peak / 2000.0).clamp(0.05, 1.0)) as f32))
                                        .rounded(sp(2.0))
                                        .bg(accent_bar),
                                ),
                        )
                })),
        )
}
