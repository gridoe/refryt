//! Minimal overlay scrollbar drawn after a `ScrollArea`, taking no layout width.
//!
//! egui's own scroll bars stay hidden (`theme.rs`) so they cannot carve space out of lists or get
//! faded by `widgets::fade_scroll_edges`. Painting this one after both the list and its edge fades
//! keeps it crisp, corner-aware, and able to sit right inside the card edge.

use egui::{CornerRadius, Id, Rect, Sense, Ui, pos2};

use crate::theme::{self, Palette};

/// Hit strip width along the card's right edge.
pub(crate) const HIT_W: f32 = 10.0;
/// Thumb width at rest (card hovered).
pub(crate) const REST_W: f32 = 3.5;
/// Thumb width while hovered or held.
pub(crate) const HOVER_W: f32 = 5.0;
/// Gap between the thumb and the card's right edge.
pub(crate) const BORDER_GAP: f32 = 2.5;
/// Gap between the thumb and the card's top and bottom on Sharp, whose corner is too small to
/// need clearing: about the same as the gap at its side.
const SHARP_GAP: f32 = 3.0;
/// Minimum thumb height so long lists stay grabbable.
pub(crate) const MIN_THUMB: f32 = 28.0;

/// Reveal fade when the pointer enters or leaves the card.
pub(crate) const REVEAL_SECS: f32 = 0.065;
/// Width and brightness fade when the pointer enters or leaves the bar strip.
pub(crate) const HOVER_SECS: f32 = 0.045;

/// Thumb alpha at card hover, the bar strip's own hover on top of that, and drag.
const CARD_ALPHA: f32 = 0.22;
const HOVER_ALPHA: f32 = 0.46;
const HELD_ALPHA: f32 = 0.54;

/// Computed track and thumb geometry, relative to the scroll viewport's top edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Metrics {
    pub(crate) top_inset: f32,
    pub(crate) thumb_y: f32,
    pub(crate) thumb_h: f32,
    pub(crate) travel: f32,
    pub(crate) max: f32,
    pub(crate) thumb_radius: f32,
}

pub(crate) fn metrics(
    view_h: f32,
    content_h: f32,
    offset_y: f32,
    top_round: bool,
    radii: theme::Radii,
) -> Option<Metrics> {
    let max = (content_h - view_h).max(0.0);
    // Follow the active Corners setting: clear of the curve on Round and Soft.
    let corner = if radii.panel <= 4 {
        SHARP_GAP
    } else {
        radii.panel as f32
    };
    let top_inset = if top_round { corner } else { 6.0 };
    let bottom_inset = corner;
    if max <= 0.5 || view_h <= top_inset + bottom_inset + 16.0 {
        return None;
    }
    let track_h = (view_h - top_inset - bottom_inset).max(1.0);
    let thumb_h = ((view_h / (view_h + max)) * track_h).clamp(MIN_THUMB.min(track_h), track_h);
    let travel = (track_h - thumb_h).max(0.0);
    let offset = offset_y.clamp(0.0, max);
    let thumb_y = top_inset
        + if max > 0.0 {
            (offset / max) * travel
        } else {
            0.0
        };
    let thumb_radius = if radii.panel <= 4 { 1.5 } else { HOVER_W / 2.0 };
    Some(Metrics {
        top_inset,
        thumb_y,
        thumb_h,
        travel,
        max,
        thumb_radius,
    })
}

/// Map a pointer Y coordinate to a scroll offset given an active grab inside the thumb.
fn drag_offset(pointer_y: f32, track_top: f32, grab_offset: f32, travel: f32, max: f32) -> f32 {
    if travel <= 0.0 || max <= 0.0 {
        return 0.0;
    }
    let frac = ((pointer_y - track_top - grab_offset) / travel).clamp(0.0, 1.0);
    frac * max
}

/// Draw the overlay scrollbar for `output` and handle track clicks and thumb drags.
///
/// `outset` shifts the bar into the surrounding card's right padding so it hugs the card edge
/// without touching the outline; `top_round` clears the card's top-right corner rounding.
/// `hover_rect` is the panel region whose hover reveals the bar.
pub(crate) fn show<R>(
    ui: &mut Ui,
    palette: &Palette,
    output: &mut egui::scroll_area::ScrollAreaOutput<R>,
    hover_rect: Rect,
    outset: f32,
    top_round: bool,
    enabled: bool,
) {
    if !enabled {
        return;
    }
    let view = output.inner_rect;
    let Some(mut m) = metrics(
        view.height(),
        output.content_size.y,
        output.state.offset.y,
        top_round,
        theme::radii(),
    ) else {
        return;
    };

    let ctx = ui.ctx().clone();
    let id = output.id.with("overlay-scrollbar");
    let drag_id: Id = id.with("drag");
    let bar_right = view.right() + outset;
    let hit_rect = Rect::from_min_max(
        pos2(bar_right - HIT_W, view.top()),
        pos2(bar_right, view.bottom()),
    );
    let response = ui.interact(hit_rect, id, Sense::click_and_drag());

    let (primary_down, press_origin, latest_pos) = ctx.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.press_origin(),
            i.pointer.latest_pos(),
        )
    });
    let stored_grab: Option<f32> = ctx.data(|d| d.get_temp(drag_id));
    let pressed_here = response.is_pointer_button_down_on();
    let clicked_here = response.clicked();

    let mut active_grab = stored_grab.filter(|_| primary_down);
    if active_grab.is_none() && (pressed_here || clicked_here) {
        let down_y = press_origin
            .or_else(|| response.interact_pointer_pos())
            .or(latest_pos)
            .map(|p| p.y);
        if let Some(y) = down_y {
            let local_y = y - view.top();
            let grab = if local_y >= m.thumb_y && local_y <= m.thumb_y + m.thumb_h {
                local_y - m.thumb_y
            } else {
                // Click on the track jumps the thumb's middle to the pointer.
                m.thumb_h / 2.0
            };
            active_grab = Some(grab);
        }
    }

    if let Some(grab) = active_grab {
        let pointer_y = response
            .interact_pointer_pos()
            .or(latest_pos)
            .or(press_origin)
            .map(|p| p.y);
        if let Some(y) = pointer_y {
            let new_offset = drag_offset(y, view.top() + m.top_inset, grab, m.travel, m.max);
            if (new_offset - output.state.offset.y).abs() > 0.01 {
                output.state.offset.y = new_offset;
                output.state.store(&ctx, output.id);
                ctx.request_repaint();
            }
            let frac = if m.max > 0.0 {
                (new_offset / m.max).clamp(0.0, 1.0)
            } else {
                0.0
            };
            m.thumb_y = m.top_inset + frac * m.travel;
        }
    }

    let held = active_grab.is_some() && primary_down;
    if held {
        ctx.data_mut(|d| d.insert_temp(drag_id, active_grab.unwrap_or(0.0)));
    } else if stored_grab.is_some() {
        ctx.data_mut(|d| d.remove::<f32>(drag_id));
    }

    let bar_hovered = response.hovered();
    let card_hovered = ui.rect_contains_pointer(hover_rect) || bar_hovered;
    if bar_hovered || held {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let reveal = ctx.animate_bool_with_time(
        id.with("reveal"),
        card_hovered || held,
        crate::widgets::anim_time(REVEAL_SECS),
    );
    let hover = ctx.animate_bool_with_time(
        id.with("hover"),
        bar_hovered || held,
        crate::widgets::anim_time(HOVER_SECS),
    );
    let alpha = if held {
        HELD_ALPHA
    } else {
        // Two tones laid over each other, so the strip's hover adds to the card's.
        1.0 - (1.0 - CARD_ALPHA * reveal) * (1.0 - HOVER_ALPHA * hover)
    };
    if alpha <= 0.002 {
        return;
    }

    let thumb_w = if held {
        HOVER_W
    } else {
        REST_W + (HOVER_W - REST_W) * hover
    };
    let thumb_right = bar_right - BORDER_GAP;
    let thumb_rect = Rect::from_min_max(
        pos2(thumb_right - thumb_w, view.top() + m.thumb_y),
        pos2(thumb_right, view.top() + m.thumb_y + m.thumb_h),
    );
    if ui.is_rect_visible(thumb_rect) {
        ui.painter().rect_filled(
            thumb_rect,
            CornerRadius::same(m.thumb_radius.round().max(1.0) as u8),
            palette.text.gamma_multiply(alpha),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, RawInput, vec2};

    fn run_scroll_frame(
        ctx: &egui::Context,
        events: Vec<Event>,
        content_h: f32,
        view_h: f32,
        enabled: bool,
    ) -> (f32, Option<Metrics>, bool) {
        let mut offset_y = 0.0;
        let mut shown = None;
        let mut painted = false;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, view_h))),
            events,
            ..Default::default()
        };
        let palette = Palette::dark();
        let mut out = ctx.run_ui(input, |ui| {
            let card = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, view_h));
            let mut area_out = egui::ScrollArea::vertical()
                .id_salt("sb-test")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.allocate_exact_size(vec2(180.0, content_h), Sense::hover());
                });
            let before = crate::widgets::painted_so_far(ui);
            show(ui, &palette, &mut area_out, card, 0.0, true, enabled);
            painted = crate::widgets::painted_so_far(ui) > before;
            offset_y = area_out.state.offset.y;
            shown = metrics(
                area_out.inner_rect.height(),
                area_out.content_size.y,
                area_out.state.offset.y,
                true,
                theme::radii(),
            );
        });
        out.textures_delta.clear();
        (offset_y, shown, painted)
    }

    #[test]
    fn hidden_when_everything_fits() {
        let ctx = egui::Context::default();
        let (_, m, painted) = run_scroll_frame(
            &ctx,
            vec![Event::PointerMoved(pos2(195.0, 100.0))],
            200.0,
            400.0,
            true,
        );
        assert!(m.is_none());
        assert!(!painted);
    }

    #[test]
    fn hidden_when_setting_is_off() {
        let ctx = egui::Context::default();
        let (_, m, painted) = run_scroll_frame(
            &ctx,
            vec![Event::PointerMoved(pos2(195.0, 100.0))],
            1200.0,
            400.0,
            false,
        );
        assert!(m.is_some());
        assert!(!painted);
    }

    #[test]
    fn track_click_jumps_thumb_middle_to_pointer() {
        let ctx = egui::Context::default();
        // Prime layout and hover over the bar strip.
        let (_, m, _) = run_scroll_frame(
            &ctx,
            vec![Event::PointerMoved(pos2(195.0, 200.0))],
            1200.0,
            400.0,
            true,
        );
        let m = m.expect("scrollbar metrics");
        let target_y = 260.0;
        let expected =
            ((target_y - m.top_inset - m.thumb_h / 2.0) / m.travel).clamp(0.0, 1.0) * m.max;
        let (offset, _, _) = run_scroll_frame(
            &ctx,
            vec![
                Event::PointerButton {
                    pos: pos2(195.0, target_y),
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: pos2(195.0, target_y),
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            1200.0,
            400.0,
            true,
        );
        assert!(
            (offset - expected).abs() < 1.0,
            "offset {offset} != expected {expected}"
        );
    }

    #[test]
    fn drag_maps_to_offset_and_tracks_outside_bar() {
        let ctx = egui::Context::default();
        let (_, m, _) = run_scroll_frame(
            &ctx,
            vec![Event::PointerMoved(pos2(195.0, 40.0))],
            1200.0,
            400.0,
            true,
        );
        let m = m.expect("scrollbar metrics");
        let start_y = m.top_inset + m.thumb_h * 0.25;
        run_scroll_frame(
            &ctx,
            vec![Event::PointerButton {
                pos: pos2(195.0, start_y),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            1200.0,
            400.0,
            true,
        );
        // Drag far to the left and well past the bottom edge (outside window).
        let (offset, _, _) = run_scroll_frame(
            &ctx,
            vec![Event::PointerMoved(pos2(-50.0, 900.0))],
            1200.0,
            400.0,
            true,
        );
        assert!(
            (offset - m.max).abs() < 0.5,
            "drag to bottom should reach max {}, got {offset}",
            m.max
        );
    }
}
