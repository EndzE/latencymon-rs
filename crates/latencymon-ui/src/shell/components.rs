use crate::theme::Palette;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[inline]
pub(crate) fn sp(px_at_100: f32) -> Rems {
    rems(px_at_100 / 16.0)
}

/// Clamps a right-click context menu anchor point inside the visible window viewport.
pub(crate) fn clamp_context_menu_pos(pos: Point<Pixels>, window: &Window) -> Point<Pixels> {
    let vp = window.viewport_size();
    let mx = pos.x.min(vp.width - px(245.0)).max(px(8.0));
    let my = pos.y.min(vp.height - px(140.0)).max(px(42.0));
    point(mx, my)
}

/// Wraps any content in a constrained flex box with an always-visible, click-and-drag
/// vertical scrollbar whenever the content overflows vertically.
pub(crate) fn scrollable_panel(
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

pub(crate) fn sort_hdr(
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

pub(crate) fn kpi_card(label: &'static str, value: String, palette: Palette) -> impl IntoElement {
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

pub(crate) fn empty_table_state(msg: &'static str, palette: Palette) -> impl IntoElement {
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

pub(crate) fn menu_section_label(label: &'static str, palette: Palette) -> impl IntoElement {
    div()
        .px(sp(12.0))
        .py(sp(2.0))
        .text_size(sp(10.0))
        .font_weight(FontWeight::BOLD)
        .text_color(palette.text_muted)
        .child(label)
}

pub(crate) fn menu_divider(palette: Palette) -> impl IntoElement {
    div()
        .my(sp(4.0))
        .mx(sp(8.0))
        .h(sp(1.0))
        .bg(palette.border_subtle)
}

pub(crate) fn option_group_label(label: &str, palette: Palette) -> impl IntoElement {
    div()
        .text_size(sp(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text_secondary)
        .child(label.to_string())
}

pub(crate) fn choice_pill(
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

pub(crate) fn toggle_row(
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

pub(crate) fn stepper_row(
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
                        .w(sp(72.0))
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

pub(crate) fn modal_backdrop(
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
