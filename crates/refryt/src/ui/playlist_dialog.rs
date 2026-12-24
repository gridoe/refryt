//! The New playlist and Edit playlist dialogs: one card in two shapes. A name, a description and
//! who can see it, with the playlist's cover beside them when there is one. A playlist of files on
//! this computer keeps only a name, so its card has only that.

use egui::{Color32, CornerRadius, Rect, Sense, Ui, UiBuilder, pos2, vec2};

use crate::app::{App, CoverChange, NewPlaylistKind};
use crate::icons::Icon;
use crate::model::{CoverEdit, PlaylistPrivacy};
use crate::theme::{self, Palette};
use crate::widgets::{self, Hint as _};

/// From the card's edge to what is in it.
const PAD: f32 = 24.0;
/// The heading's row, and the air under it and above the foot.
const HEAD_H: f32 = 32.0;
const GAP: f32 = 16.0;
const FIELD_H: f32 = 40.0;
const FIELD_GAP: f32 = 12.0;
const COVER: f32 = 180.0;
/// The visibility's pill is this high too.
const FOOT_H: f32 = 36.0;
/// The description's height with no cover beside it to match.
const AREA_H: f32 = 104.0;

/// What was pressed in a dialog this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Confirm,
    Dismiss,
}

/// The cover beside the fields.
struct Cover<'a> {
    /// `None` while the picture is on its way.
    texture: Option<egui::TextureHandle>,
    edit: CoverEdit,
    /// Something other than the playlist's present cover is waiting to be saved.
    changed: bool,
    /// Whose playlist it is.
    channel: &'a str,
    asked: &'a mut Option<CoverAsk>,
}

/// What was asked of the cover this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoverAsk {
    Choose,
    Remove,
    Undo,
    Verify,
}

/// Where YouTube verifies a channel's phone number.
const VERIFY_URL: &str = "https://www.youtube.com/verify";

/// What a dialog edits. `None` leaves that part out of the card.
struct Fields<'a> {
    title: &'a mut String,
    description: Option<&'a mut String>,
    /// The visibility chosen, itself `None` while the playlist's own is not known.
    privacy: Option<&'a mut Option<PlaylistPrivacy>>,
}

/// The new-playlist dialog, when one is open.
pub(crate) fn new_playlist(app: &mut App, ui: &mut Ui) {
    let Some(mut new) = app.new_playlist.take() else {
        return;
    };
    let local = matches!(app.new_playlist_kind, NewPlaylistKind::Local { .. });
    let mut privacy = Some(new.privacy);
    let answer = dialog(
        ui,
        &app.palette,
        "New playlist",
        "Create",
        Fields {
            title: &mut new.title,
            description: (!local).then_some(&mut new.description),
            privacy: (!local).then_some(&mut privacy),
        },
        None,
    );
    new.privacy = privacy.unwrap_or(new.privacy);
    match answer {
        Some(Answer::Confirm) => match std::mem::take(&mut app.new_playlist_kind) {
            NewPlaylistKind::YouTube { video_ids } => app.create_playlist(new, video_ids),
            NewPlaylistKind::Local { track_paths } => {
                app.create_local_playlist(new.title.trim().to_owned(), track_paths);
            }
        },
        Some(Answer::Dismiss) => {}
        None => app.new_playlist = Some(new),
    }
}

/// The edit dialog, when one is open.
pub(crate) fn edit_playlist(app: &mut App, ui: &mut Ui) {
    let Some(mut editor) = app.playlist_edit.take() else {
        return;
    };
    let local = editor.is_local;
    let mut asked = None;
    let cover = if local {
        None
    } else {
        Some(Cover {
            texture: match &editor.cover {
                CoverChange::Keep => crate::ui::art_texture(
                    &mut app.images,
                    &app.backend,
                    ui.ctx(),
                    editor.art.as_ref(),
                    COVER,
                )
                .cloned(),
                CoverChange::Use { preview, .. } => Some(preview.clone()),
                // What YouTube will make of the songs is only known once it has.
                CoverChange::Remove => None,
            },
            edit: editor.cover_edit,
            changed: !matches!(editor.cover, CoverChange::Keep),
            channel: &editor.channel,
            asked: &mut asked,
        })
    };
    let answer = dialog(
        ui,
        &app.palette,
        "Edit playlist",
        "Save",
        Fields {
            title: &mut editor.title,
            description: (!local).then_some(&mut editor.description),
            privacy: (!local).then_some(&mut editor.privacy),
        },
        cover,
    );
    match asked {
        Some(CoverAsk::Remove) => editor.cover = CoverChange::Remove,
        Some(CoverAsk::Undo) => editor.cover = CoverChange::Keep,
        Some(CoverAsk::Verify) => crate::open_url(VERIFY_URL),
        Some(CoverAsk::Choose) | None => {}
    }
    if answer != Some(Answer::Dismiss) {
        app.playlist_edit = Some(editor);
    }
    if asked == Some(CoverAsk::Choose) {
        app.pick_playlist_cover();
    }
    if answer == Some(Answer::Confirm) {
        app.save_playlist_editor();
    }
}

/// Draw the card over the dimmed window. `cover` is the playlist's picture, for a dialog that has
/// one to show.
fn dialog(
    ui: &mut Ui,
    palette: &Palette,
    heading: &str,
    confirm: &str,
    fields: Fields<'_>,
    cover: Option<Cover<'_>>,
) -> Option<Answer> {
    let screen = ui.ctx().input(|i| i.raw.screen_rect)?;
    let full_form = fields.description.is_some();
    let middle_h = if cover.is_some() {
        COVER
    } else if full_form {
        FIELD_H + FIELD_GAP + AREA_H
    } else {
        FIELD_H
    };
    let width: f32 = match (&cover, full_form) {
        (Some(_), _) => 524.0,
        (None, true) => 420.0,
        (None, false) => 380.0,
    };
    let height = 2.0 * PAD + HEAD_H + GAP + middle_h + GAP + FOOT_H;
    let size = vec2(width.min(screen.width() - 24.0), height);

    // The visibility menu opens over the card: Escape, or a press outside, closes only that.
    let menu_open = egui::Popup::is_any_open(ui.ctx());
    let mut answer = None;
    egui::Area::new(egui::Id::new("ytm-playlist-dialog"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .interactable(true)
        .show(ui.ctx(), |ui| {
            let (full, backdrop) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(full, 0.0, Color32::from_black_alpha(150));
            // A hair above true centre so it clears the player bar.
            let card = Rect::from_center_size(full.center() - vec2(0.0, 12.0), size);
            // Only a click outside the card dismisses: one in a gap between fields falls through
            // to the backdrop too, and must not throw away what was typed.
            if !menu_open
                && backdrop.clicked()
                && backdrop
                    .interact_pointer_pos()
                    .is_some_and(|pos| !card.contains(pos))
            {
                answer = Some(Answer::Dismiss);
            }
            paint_card(ui, palette, card);
            answer = contents(
                ui,
                palette,
                card.shrink(PAD),
                heading,
                confirm,
                fields,
                cover,
            )
            .or(answer);
            if !menu_open && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                answer = Some(Answer::Dismiss);
            }
        });
    answer
}

/// The card and the soft shadow under it.
fn paint_card(ui: &Ui, palette: &Palette, card: Rect) {
    let radius = CornerRadius::same(theme::radii().popup);
    ui.painter().add(
        egui::Shadow {
            offset: [0, 8],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(110),
        }
        .as_shape(card, radius),
    );
    ui.painter().rect_filled(card, radius, palette.overlay);
}

fn contents(
    ui: &mut Ui,
    palette: &Palette,
    area: Rect,
    heading: &str,
    confirm: &str,
    fields: Fields<'_>,
    cover: Option<Cover<'_>>,
) -> Option<Answer> {
    let Fields {
        title,
        description,
        privacy,
    } = fields;
    let mut answer = None;

    // The heading, and the ✕ at its end.
    let head = Rect::from_min_size(area.min, vec2(area.width(), HEAD_H));
    ui.painter().text(
        head.left_center(),
        egui::Align2::LEFT_CENTER,
        heading,
        theme::bold(22.0),
        palette.text,
    );
    let close = Rect::from_center_size(
        // Its glyph, not its hover circle, lines up with the fields' right edge.
        pos2(head.right() - 9.0, head.center().y),
        vec2(HEAD_H, HEAD_H),
    );
    let mut corner = ui.new_child(UiBuilder::new().max_rect(close));
    if widgets::icon_button(&mut corner, palette, Icon::X, 18.0, false)
        .hint("Close")
        .clicked()
    {
        answer = Some(Answer::Dismiss);
    }

    // The cover, then the fields beside it.
    let top = head.bottom() + GAP;
    let mut left = area.left();
    let area_h = match cover {
        Some(cover) => {
            let slot = Rect::from_min_size(pos2(left, top), vec2(COVER, COVER));
            show_cover(ui, palette, slot, cover);
            left = slot.right() + GAP;
            COVER - FIELD_H - FIELD_GAP
        }
        None => AREA_H,
    };
    let name = Rect::from_min_max(pos2(left, top), pos2(area.right(), top + FIELD_H));
    let title_id = egui::Id::new("ytm-playlist-dialog-title");
    if wants_caret(ui) {
        ui.memory_mut(|m| m.request_focus(title_id));
    }
    let entered = field(ui, palette, name, title_id, |ui| {
        ui.add(
            egui::TextEdit::singleline(title)
                .id(title_id)
                .hint_text(egui::RichText::new("Add a name").color(palette.dim))
                .text_color(palette.text)
                .desired_width(f32::INFINITY)
                .frame(egui::Frame::NONE)
                .font(theme::regular(14.0)),
        )
    });
    let mut save = entered.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let mut bottom = name.bottom();
    if let Some(description) = description {
        let slot = Rect::from_min_size(pos2(left, bottom + FIELD_GAP), vec2(name.width(), area_h));
        bottom = slot.bottom();
        let id = egui::Id::new("ytm-playlist-dialog-description");
        field(ui, palette, slot, id, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("ytm-playlist-dialog-scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(description)
                            .id(id)
                            .hint_text(
                                egui::RichText::new("Add an optional description")
                                    .color(palette.dim),
                            )
                            .text_color(palette.text)
                            .desired_width(f32::INFINITY)
                            // Fills the field, so a click anywhere in it is a click in the text.
                            .min_size(vec2(0.0, slot.height() - 20.0))
                            .frame(egui::Frame::NONE)
                            .font(theme::regular(13.5)),
                    )
                })
                .inner
        });
    }

    // The foot: who can see it, and the button.
    let foot = Rect::from_min_size(pos2(area.left(), bottom + GAP), vec2(area.width(), FOOT_H));
    if let Some(privacy) = privacy {
        let labels = PlaylistPrivacy::ALL.map(PlaylistPrivacy::label);
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(foot)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let picked = widgets::outline_dropdown(
            &mut row,
            palette,
            egui::Id::new("ytm-playlist-dialog-privacy"),
            privacy.map(PlaylistPrivacy::label),
            "Visibility",
            &labels,
        );
        if let Some(i) = picked {
            *privacy = Some(PlaylistPrivacy::ALL[i]);
        }
    }
    let ready = !title.trim().is_empty();
    save |= confirm_button(ui, palette, foot, confirm, ready);
    if save && ready {
        answer = Some(Answer::Confirm);
    }
    answer
}

/// Whether to put the caret in the name now: once each time the dialog opens, on the first pass
/// that can keep it. The hidden pass that only measures a new area cannot, and nor can the one
/// with the click that opened the dialog, which lands outside the field and takes the focus away.
fn wants_caret(ui: &Ui) -> bool {
    let id = egui::Id::new("ytm-playlist-dialog-caret");
    let now = ui.ctx().cumulative_frame_nr();
    let ready = !ui.is_sizing_pass() && ui.is_enabled() && !ui.input(|i| i.pointer.any_click());
    ui.ctx().data_mut(|d| {
        let (seen, given) = d.get_temp::<(u64, bool)>(id).unwrap_or_default();
        // A frame without the dialog in between: it was closed, and this is another opening.
        let given = given && seen + 1 >= now;
        d.insert_temp(id, (now, given || ready));
        ready && !given
    })
}

/// A filled text field: lighter than the card, with an edge while it has the caret.
fn field(
    ui: &mut Ui,
    palette: &Palette,
    rect: Rect,
    id: egui::Id,
    add: impl FnOnce(&mut Ui) -> egui::Response,
) -> egui::Response {
    let focused = ui.memory(|m| m.has_focus(id));
    // Under the text, so the padding around it takes the click for it.
    let padding = ui.interact(rect, id.with("padding"), Sense::click());
    ui.painter().rect(
        rect,
        CornerRadius::same(theme::radii().small),
        palette.surface,
        egui::Stroke::new(
            1.0,
            if focused {
                palette.outline
            } else {
                Color32::TRANSPARENT
            },
        ),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink2(vec2(12.0, 10.0));
    let mut inside = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    inside.set_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect()));
    let response = add(&mut inside);
    if padding.hovered() || response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    if padding.clicked() {
        ui.memory_mut(|m| m.request_focus(id));
    }
    response
}

/// The cover, and on one that can be changed, a hover that says so and what a click offers.
fn show_cover(ui: &mut Ui, palette: &Palette, slot: Rect, cover: Cover<'_>) {
    paint_cover(ui, palette, slot, cover.texture.as_ref());
    if cover.edit == CoverEdit::No {
        return;
    }
    let id = egui::Id::new("ytm-playlist-dialog-cover");
    let response = ui.interact(slot, id, Sense::click());
    let menu = id.with("menu");
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let shade = if egui::Popup::is_id_open(ui.ctx(), menu) {
        1.0
    } else {
        widgets::lit(ui, &response)
    };
    if shade > 0.0 {
        let radius = CornerRadius::same(theme::radii().small);
        // Black and white whatever the theme: it lies on a picture.
        ui.painter().rect_filled(
            slot,
            radius,
            Color32::from_black_alpha((shade * 150.0) as u8),
        );
        let white = Color32::WHITE.gamma_multiply(shade);
        let icon = Rect::from_center_size(slot.center() - vec2(0.0, 12.0), vec2(28.0, 28.0));
        Icon::Pencil.image(white, 28.0).paint_at(ui, icon);
        ui.painter().text(
            slot.center() + vec2(0.0, 20.0),
            egui::Align2::CENTER_CENTER,
            "Change cover",
            theme::semibold(13.0),
            white,
        );
    }

    if cover.edit == CoverEdit::NeedsPhone {
        if verify_notice(ui, palette, menu, &response, cover.channel) {
            *cover.asked = Some(CoverAsk::Verify);
        }
        return;
    }
    let mut rows = vec![(Icon::Pencil, "Choose a picture", CoverAsk::Choose)];
    if cover.changed {
        rows.push((Icon::X, "Undo", CoverAsk::Undo));
    } else if cover.edit == CoverEdit::Custom {
        rows.push((Icon::Trash2, "Remove picture", CoverAsk::Remove));
    }
    // With one thing to do there is no menu to open for it.
    if let [(_, _, only)] = rows[..] {
        if response.clicked() {
            *cover.asked = Some(only);
        }
        return;
    }
    cover_popup(ui, palette, menu, &response, 184.0, |mui| {
        for (icon, label, ask) in &rows {
            if widgets::menu_item(mui, palette, *icon, label, None).clicked() {
                *cover.asked = Some(*ask);
                mui.close();
            }
        }
    });
}

/// Why this channel's covers can't be changed yet, and the way to put that right. True when that
/// was pressed.
fn verify_notice(
    ui: &Ui,
    palette: &Palette,
    id: egui::Id,
    response: &egui::Response,
    channel: &str,
) -> bool {
    let mut pressed = false;
    let channel = channel.trim();
    let which = if channel.is_empty() {
        "this channel".to_owned()
    } else {
        format!("“{channel}”")
    };
    cover_popup(ui, palette, id, response, 260.0, |mui| {
        egui::Frame::new()
            .inner_margin(egui::Margin::same(8))
            .show(mui, |mui| {
                mui.label(
                    egui::RichText::new(format!(
                        "YouTube only lets a channel with a verified phone number change covers. \
                         Verify {which}, then open the playlist again."
                    ))
                    .font(theme::regular(13.0))
                    .color(palette.text),
                );
                mui.add_space(8.0);
                if widgets::outline_button(mui, palette, "Verify on YouTube").clicked() {
                    pressed = true;
                    mui.close();
                }
            });
    });
    pressed
}

/// A popup under the cover, opened and closed by clicks on it.
fn cover_popup(
    ui: &Ui,
    palette: &Palette,
    id: egui::Id,
    response: &egui::Response,
    width: f32,
    add: impl FnOnce(&mut Ui),
) {
    egui::Popup::from_response(response)
        .id(id)
        .kind(egui::PopupKind::Menu)
        .frame(widgets::menu_frame(ui, palette))
        .layout(egui::Layout::top_down(egui::Align::Min))
        .align(egui::RectAlign::BOTTOM_START)
        .width(width)
        .gap(4.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .open_memory(response.clicked().then_some(egui::SetOpenCommand::Toggle))
        .show(add);
}

fn paint_cover(ui: &Ui, palette: &Palette, slot: Rect, texture: Option<&egui::TextureHandle>) {
    let radius = CornerRadius::same(theme::radii().small);
    ui.painter().add(
        egui::Shadow {
            offset: [0, 4],
            blur: 16,
            spread: 0,
            color: Color32::from_black_alpha(90),
        }
        .as_shape(slot, radius),
    );
    ui.painter().rect_filled(slot, radius, palette.surface);
    match texture {
        Some(texture) => {
            egui::Image::new((texture.id(), slot.size()))
                .corner_radius(radius)
                .paint_at(ui, slot);
        }
        None => Icon::Music
            .image(palette.dim, 56.0)
            .paint_at(ui, Rect::from_center_size(slot.center(), vec2(56.0, 56.0))),
    }
}

/// The button at the foot's right end. Dimmed, and deaf, until the playlist has a name.
fn confirm_button(ui: &mut Ui, palette: &Palette, foot: Rect, label: &str, ready: bool) -> bool {
    let font = theme::bold(13.0);
    let text_w = widgets::text_width(ui, label, &font);
    let rect = Rect::from_min_max(
        pos2(foot.right() - text_w.ceil() - 40.0, foot.top()),
        foot.max,
    );
    let sense = if ready {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, egui::Id::new("ytm-playlist-dialog-confirm"), sense);
    let towards = if palette.dark {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    let lit = if ready {
        widgets::lit(ui, &response)
    } else {
        0.0
    };
    let mut fill = widgets::mix(palette.text, towards, 0.2 * lit);
    if response.is_pointer_button_down_on() && ready {
        fill = fill.gamma_multiply(0.85);
    }
    let shown = if ready { 1.0 } else { 0.5 };
    ui.painter()
        .rect_filled(rect, theme::pill(rect), fill.gamma_multiply(shown));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font,
        palette.window,
    );
    if response.hovered() && ready {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many times the caret is handed out over one frame of an open dialog.
    fn frame(ctx: &egui::Context, events: Vec<egui::Event>, open: bool) -> usize {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut given = 0;
        let mut output = ctx.run_ui(input, |ui| {
            if open {
                egui::Area::new(egui::Id::new("dialog")).show(ui.ctx(), |ui| {
                    ui.allocate_space(vec2(100.0, 100.0));
                    given += usize::from(wants_caret(ui));
                });
            }
        });
        output.textures_delta.clear();
        given
    }

    fn button(pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: pos2(5.0, 5.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn the_name_gets_the_caret_once_each_time_the_dialog_opens() {
        let ctx = egui::Context::default();
        for _ in 0..2 {
            frame(&ctx, vec![button(true)], false);
            // The frame of the click that opened it would lose the caret to that click.
            assert_eq!(frame(&ctx, vec![button(false)], true), 0);
            assert_eq!(frame(&ctx, Vec::new(), true), 1);
            assert_eq!(frame(&ctx, Vec::new(), true), 0);
            frame(&ctx, Vec::new(), false);
        }
    }
}
