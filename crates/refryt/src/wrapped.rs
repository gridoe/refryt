//! Shareable listening-stats PNG card, rendered offscreen in the active theme's colours.
//!
//! Draws directly onto a `tiny_skia::Pixmap` with vector glyph outlines extracted from the
//! bundled variable `InterVariable.ttf` (plus the same system CJK and Noto Emoji fallbacks the UI
//! uses) via `skrifa`. Every colour is derived at export time from the live [`Palette`], so built-
//! in themes, custom CSS themes, and system themes all carry through automatically.

use anyhow::{Context, Result};
use chrono::{Datelike, Days, Local, NaiveDate};
use egui::Color32;
use image::imageops::FilterType;
use skrifa::instance::Size;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::{FileRef, TableProvider as _};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use tiny_skia::{
    Color, FillRule, GradientStop, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point,
    RadialGradient, Rect, SpreadMode, Stroke, Transform,
};
use unicode_bidi::BidiInfo;
use unicode_segmentation::UnicodeSegmentation as _;

use crate::listening_stats::{Report, StatsRange};
use crate::model::Entry;
use crate::theme::{self, Palette};

/// Card dimensions in pixels (portrait poster aspect).
pub const CARD_W: u32 = 1080;
pub const CARD_H: u32 = 1720;

/// Content margins and two-column grid below the hero masthead.
const MARGIN_X: f32 = 76.0;
const COL_GAP: f32 = 48.0;
const COL_W: f32 = (CARD_W as f32 - MARGIN_X * 2.0 - COL_GAP) / 2.0;
const COL1_X: f32 = MARGIN_X;
const COL2_X: f32 = MARGIN_X + COL_W + COL_GAP;

/// How many top artists and songs the card lists.
const TOP_COUNT: usize = 5;

const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/icons/app/refryt-128.png");

/// Everything needed to draw a card without touching app state or the network.
#[derive(Clone, Debug)]
pub struct CardData {
    pub range: StatsRange,
    /// Bold masthead headline (e.g. "2026", "LAST 4 WEEKS", "THIS WEEK", "ALL TIME").
    pub headline: String,
    /// Optional smaller date-range line shown beneath the headline for ranged windows.
    pub date_range: Option<String>,
    pub top_artists: Vec<String>,
    pub top_songs: Vec<String>,
    /// Listening time in whole seconds.
    pub seconds: u64,
    pub plays: u64,
    /// #1 artist's YouTube Music channel id, when known (used to fetch their real portrait).
    pub top_artist_id: Option<String>,
    /// #1 artist's name (fallback artist search when a Takeout import has no channel id).
    pub top_artist_name: Option<String>,
    /// Fallback cover URL when offline or when no artist portrait is found.
    pub cover_url: Option<String>,
}

impl CardData {
    pub fn from_report(report: &Report) -> Self {
        Self::from_report_on(report, Local::now().date_naive())
    }

    fn from_report_on(report: &Report, today: NaiveDate) -> Self {
        let top_artists: Vec<String> = report
            .top_artists
            .iter()
            .take(TOP_COUNT)
            .filter_map(|e| match e {
                Entry::Artist(a) => Some(a.name.clone()),
                _ => None,
            })
            .collect();
        let top_songs: Vec<String> = report
            .top_songs
            .iter()
            .take(TOP_COUNT)
            .filter_map(|e| match e {
                Entry::Song(t) | Entry::Video(t) => Some(t.title.clone()),
                _ => None,
            })
            .collect();
        let (top_artist_id, top_artist_name, artist_fallback_art) = match report.top_artists.first()
        {
            Some(Entry::Artist(a)) => (
                (!a.id.is_empty()).then(|| a.id.clone()),
                Some(a.name.clone()),
                a.thumbnail.as_deref().map(str::to_owned),
            ),
            _ => (None, None, None),
        };
        let cover_url = artist_fallback_art.or_else(|| {
            report.top_songs.first().and_then(|e| match e {
                Entry::Song(t) | Entry::Video(t) => t.thumbnail.as_deref().map(str::to_owned),
                _ => None,
            })
        });
        let (headline, date_range) = range_heading(report.range, today);

        Self {
            range: report.range,
            headline,
            date_range,
            top_artists,
            top_songs,
            seconds: report.seconds,
            plays: report.plays,
            top_artist_id,
            top_artist_name,
            cover_url,
        }
    }
}

/// Big headline + optional date-range line matching [`StatsRange`]'s exact window.
fn range_heading(range: StatsRange, today: NaiveDate) -> (String, Option<String>) {
    match range {
        StatsRange::Today => ("TODAY".to_owned(), Some(format_single_date(today))),
        StatsRange::Week => {
            let start = today - Days::new(u64::from(today.weekday().num_days_from_monday()));
            ("THIS WEEK".to_owned(), Some(format_date_span(start, today)))
        }
        StatsRange::FourWeeks => {
            let start = today - Days::new(28);
            (
                "LAST 4 WEEKS".to_owned(),
                Some(format_date_span(start, today)),
            )
        }
        StatsRange::SixMonths => {
            let start = today - Days::new(183);
            (
                "LAST 6 MONTHS".to_owned(),
                Some(format_date_span(start, today)),
            )
        }
        StatsRange::Year => (today.year().to_string(), None),
        StatsRange::All => (
            "ALL TIME".to_owned(),
            Some(format!("Through {}", format_single_date(today))),
        ),
    }
}

fn format_single_date(date: NaiveDate) -> String {
    format!(
        "{} {}, {}",
        month_abbr(date.month()),
        date.day(),
        date.year()
    )
}

fn format_date_span(start: NaiveDate, end: NaiveDate) -> String {
    if start == end {
        return format_single_date(end);
    }
    if start.year() != end.year() {
        format!(
            "{} {}, {} – {} {}, {}",
            month_abbr(start.month()),
            start.day(),
            start.year(),
            month_abbr(end.month()),
            end.day(),
            end.year()
        )
    } else if start.month() == end.month() {
        format!(
            "{} {} – {}, {}",
            month_abbr(start.month()),
            start.day(),
            end.day(),
            end.year()
        )
    } else {
        format!(
            "{} {} – {} {}, {}",
            month_abbr(start.month()),
            start.day(),
            month_abbr(end.month()),
            end.day(),
            end.year()
        )
    }
}

fn month_abbr(month: u32) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    }
}

/// Suggested filename for the Save dialog.
pub fn default_filename(range: StatsRange) -> String {
    let slug = match range {
        StatsRange::Today => "today".to_owned(),
        StatsRange::Week => "this-week".to_owned(),
        StatsRange::FourWeeks => "4-weeks".to_owned(),
        StatsRange::SixMonths => "6-months".to_owned(),
        StatsRange::Year => range.label(),
        StatsRange::All => "all-time".to_owned(),
    };
    format!("refryt-wrapped-{slug}.png")
}

/// Render the card to PNG bytes. `cover_bytes` is the optional raw encoded image (JPEG/PNG/WebP)
/// for the hero artist portrait; missing or undecodable art falls back cleanly to a themed
/// placeholder.
pub fn render_png(
    data: &CardData,
    palette: &Palette,
    cover_bytes: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let pixmap = render_pixmap(data, palette, cover_bytes)?;
    pixmap.encode_png().context("encode wrapped PNG")
}

fn render_pixmap(data: &CardData, palette: &Palette, cover_bytes: Option<&[u8]>) -> Result<Pixmap> {
    let mut pixmap = Pixmap::new(CARD_W, CARD_H).context("allocate wrapped pixmap")?;
    let fonts = FontStack::load(data);
    let colors = CardColors::from_palette(palette);

    // 1. Solid card background in the active theme's panel colour.
    pixmap.fill(colors.bg);

    // 2. Magazine-style masthead: ambient theme glow, bold display heading, rounded portrait.
    draw_masthead(&mut pixmap, &fonts, data, &colors, cover_bytes);

    // 3. Familiar bottom half: Top Artists & Top Songs (1–5), Minutes Listened & Plays, footer.
    draw_top_lists(&mut pixmap, &fonts, data, &colors);
    draw_headline_stats(&mut pixmap, &fonts, data, &colors);
    draw_footer(&mut pixmap, &fonts, &colors);

    Ok(pixmap)
}

/// Resolved colours derived dynamically from whatever [`Palette`] is active.
struct CardColors {
    dark: bool,
    bg: Color,
    surface: Color,
    ink: Color,
    muted: Color,
    accent: Color,
}

impl CardColors {
    fn from_palette(p: &Palette) -> Self {
        Self {
            dark: p.dark,
            bg: opaque(p.panel),
            surface: opaque(p.surface),
            ink: opaque(p.text),
            muted: opaque(p.secondary),
            accent: opaque(p.accent),
        }
    }
}

fn draw_masthead(
    pixmap: &mut Pixmap,
    fonts: &FontStack,
    data: &CardData,
    c: &CardColors,
    cover_bytes: Option<&[u8]>,
) {
    // Soft ambient radial glow behind the upper half, tinted by the theme's accent.
    let peak_alpha = if c.dark { 0.25 } else { 0.17 };
    let mid_alpha = if c.dark { 0.09 } else { 0.06 };
    if let Some(shader) = RadialGradient::new(
        Point::from_xy(CARD_W as f32 * 0.5, 430.0),
        Point::from_xy(CARD_W as f32 * 0.5, 430.0),
        640.0,
        vec![
            GradientStop::new(0.0, scale_alpha(c.accent, peak_alpha)),
            GradientStop::new(0.50, scale_alpha(c.accent, mid_alpha)),
            GradientStop::new(1.0, scale_alpha(c.accent, 0.0)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    ) && let Some(rect) = Rect::from_xywh(0.0, 0.0, CARD_W as f32, 1020.0)
    {
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }

    // Quiet uppercase kicker at the top-left.
    draw_text(
        pixmap,
        fonts,
        "LISTENING STATS",
        MARGIN_X,
        88.0,
        21.0,
        700.0,
        0.16,
        c.muted,
    );

    let max_text_w = CARD_W as f32 - MARGIN_X * 2.0;
    let (cover_size, cover_y) = if data.date_range.is_none() {
        // Year view: towering centred numerals overlapped cleanly by the top of the portrait.
        let head_pt = fit_size(
            fonts,
            &data.headline,
            224.0,
            110.0,
            900.0,
            -0.04,
            max_text_w,
        );
        let head_w = fonts.measure(&data.headline, head_pt, 900.0, -0.04);
        let head_x = (CARD_W as f32 - head_w) * 0.5;
        draw_text(
            pixmap,
            fonts,
            &data.headline,
            head_x,
            286.0,
            head_pt,
            900.0,
            -0.04,
            c.accent,
        );
        (580_u32, 246.0_f32)
    } else {
        // Ranged view: bold full-width headline ("LAST 4 WEEKS") with the actual date range
        // tucked cleanly underneath in quieter medium text.
        let head_pt = fit_size(
            fonts,
            &data.headline,
            110.0,
            62.0,
            900.0,
            -0.035,
            max_text_w,
        );
        draw_text(
            pixmap,
            fonts,
            &data.headline,
            MARGIN_X - 3.0,
            192.0,
            head_pt,
            900.0,
            -0.035,
            c.accent,
        );
        if let Some(sub) = &data.date_range {
            draw_text(
                pixmap, fonts, sub, MARGIN_X, 238.0, 28.0, 500.0, 0.0, c.muted,
            );
        }
        (556_u32, 276.0_f32)
    };

    let cover_x = (CARD_W as f32 - cover_size as f32) * 0.5;
    let cover_radius = 34.0;

    // Soft elevated drop shadow under the rounded portrait.
    for (dy, spread, alpha) in [(16.0_f32, 8.0_f32, 0.14_f32), (8.0, 2.0, 0.18)] {
        if let Some(path) = rounded_rect_path(
            cover_x - spread * 0.5,
            cover_y + dy,
            cover_size as f32 + spread,
            cover_size as f32 + spread,
            cover_radius + spread * 0.25,
        ) {
            let mut paint = Paint {
                anti_alias: true,
                ..Paint::default()
            };
            paint.set_color(Color::from_rgba(0.0, 0.0, 0.0, alpha).unwrap());
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    // Rounded-square hero artist portrait (clipped with an anti-aliased rounded-rect mask).
    let cover_pm = cover_bytes
        .and_then(|bytes| decode_square_cover(bytes, cover_size))
        .unwrap_or_else(|| placeholder_cover(cover_size, c));
    let mut cover_clip = Mask::new(CARD_W, CARD_H).expect("cover clip mask");
    if let Some(path) = rounded_rect_path(
        cover_x,
        cover_y,
        cover_size as f32,
        cover_size as f32,
        cover_radius,
    ) {
        cover_clip.fill_path(&path, FillRule::Winding, true, Transform::identity());
    }
    pixmap.draw_pixmap(
        cover_x as i32,
        cover_y as i32,
        cover_pm.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        Some(&cover_clip),
    );

    // Crisp hairline rim around the portrait so dark photos stay defined on dark themes.
    if let Some(path) = rounded_rect_path(
        cover_x,
        cover_y,
        cover_size as f32,
        cover_size as f32,
        cover_radius,
    ) {
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        paint.set_color(scale_alpha(c.ink, if c.dark { 0.16 } else { 0.12 }));
        let stroke = Stroke {
            width: 2.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_top_lists(pixmap: &mut Pixmap, fonts: &FontStack, data: &CardData, c: &CardColors) {
    let heading_y = 934.0;
    let rows_start_y = 996.0;
    let row_pitch = 58.0;
    let rank_gutter = 38.0;

    draw_text(
        pixmap,
        fonts,
        "Top Artists",
        COL1_X,
        heading_y,
        26.0,
        500.0,
        0.0,
        c.muted,
    );
    draw_text(
        pixmap,
        fonts,
        "Top Songs",
        COL2_X,
        heading_y,
        26.0,
        500.0,
        0.0,
        c.muted,
    );

    for (i, artist) in data.top_artists.iter().take(TOP_COUNT).enumerate() {
        let y = rows_start_y + i as f32 * row_pitch;
        let rank = (i + 1).to_string();
        draw_text(pixmap, fonts, &rank, COL1_X, y, 32.0, 700.0, 0.0, c.ink);
        let title = fonts.truncate(artist, 32.0, 700.0, -0.01, COL_W - rank_gutter);
        draw_text(
            pixmap,
            fonts,
            &title,
            COL1_X + rank_gutter,
            y,
            32.0,
            700.0,
            -0.01,
            c.ink,
        );
    }

    for (i, song) in data.top_songs.iter().take(TOP_COUNT).enumerate() {
        let y = rows_start_y + i as f32 * row_pitch;
        let rank = (i + 1).to_string();
        draw_text(pixmap, fonts, &rank, COL2_X, y, 32.0, 700.0, 0.0, c.ink);
        let title = fonts.truncate(song, 32.0, 700.0, -0.01, COL_W - rank_gutter);
        draw_text(
            pixmap,
            fonts,
            &title,
            COL2_X + rank_gutter,
            y,
            32.0,
            700.0,
            -0.01,
            c.ink,
        );
    }
}

fn draw_headline_stats(pixmap: &mut Pixmap, fonts: &FontStack, data: &CardData, c: &CardColors) {
    let label_y = 1358.0;
    let value_y = 1464.0;

    draw_text(
        pixmap,
        fonts,
        "Minutes Listened",
        COL1_X,
        label_y,
        26.0,
        500.0,
        0.0,
        c.muted,
    );
    draw_text(
        pixmap, fonts, "Plays", COL2_X, label_y, 26.0, 500.0, 0.0, c.muted,
    );

    let minutes = format_minutes(data.seconds);
    let plays = format_commas(data.plays);

    let min_size = fit_size(fonts, &minutes, 86.0, 48.0, 800.0, -0.025, COL_W);
    let plays_size = fit_size(fonts, &plays, 86.0, 48.0, 800.0, -0.025, COL_W);
    // Keep both headline figures at the same size so the row reads as a matched pair.
    let size = min_size.min(plays_size);

    draw_text(
        pixmap, fonts, &minutes, COL1_X, value_y, size, 800.0, -0.025, c.ink,
    );
    draw_text(
        pixmap, fonts, &plays, COL2_X, value_y, size, 800.0, -0.025, c.ink,
    );
}

fn draw_footer(pixmap: &mut Pixmap, fonts: &FontStack, c: &CardColors) {
    let center_y = 1620.0;

    // Theme-matched monochrome Refryt mark on the bottom-left.
    let icon_size = 68_u32;
    if let Some(icon_pm) = decode_monochrome_icon(APP_ICON_PNG, icon_size, c.ink) {
        pixmap.draw_pixmap(
            MARGIN_X as i32,
            (center_y - icon_size as f32 * 0.5).round() as i32,
            icon_pm.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }

    // Wordmark on the bottom-right, aligned to the right margin.
    let brand = "REFRYT.TOP";
    let brand_size = 28.0;
    let tracking = 0.08;
    let w = fonts.measure(brand, brand_size, 700.0, tracking);
    let x = CARD_W as f32 - MARGIN_X - w;
    let baseline = center_y + brand_size * 0.35;
    draw_text(
        pixmap, fonts, brand, x, baseline, brand_size, 700.0, tracking, c.ink,
    );
}

/// Build an anti-aliased rounded rectangle path.
fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    // Cubic Bezier approximation constant for a quarter circle.
    let k = r * 0.552_284_8;
    let x2 = x + w;
    let y2 = y + h;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x2 - r, y);
    pb.cubic_to(x2 - r + k, y, x2, y + r - k, x2, y + r);
    pb.line_to(x2, y2 - r);
    pb.cubic_to(x2, y2 - r + k, x2 - r + k, y2, x2 - r, y2);
    pb.line_to(x + r, y2);
    pb.cubic_to(x + r - k, y2, x, y2 - r + k, x, y2 - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Center-crop to a square and resize cleanly for the hero portrait.
fn decode_square_cover(bytes: &[u8], size: u32) -> Option<Pixmap> {
    let img = image::load_from_memory(bytes).ok()?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    let side = w.min(h);
    let x = (w - side) / 2;
    let y = (h - side) / 2;
    let cropped = img.crop_imm(x, y, side, side);
    let resized = cropped
        .resize_exact(size, size, FilterType::Lanczos3)
        .to_rgba8();
    rgba_to_pixmap(resized.into_raw(), size, size)
}

/// Turn the bundled gear-and-play app icon into a crisp single-ink stamp so the footer mark
/// harmonises with every theme (light, dark, warm, or monochrome). The icon's bright outer gear
/// and play triangle become `ink`, while its dark inner grooves cut away to the card background.
fn decode_monochrome_icon(bytes: &[u8], size: u32, ink: Color) -> Option<Pixmap> {
    let img = image::load_from_memory(bytes).ok()?;
    let resized = img
        .resize_exact(size, size, FilterType::Lanczos3)
        .to_rgba8();
    let ir = (ink.red() * 255.0).round() as u8;
    let ig = (ink.green() * 255.0).round() as u8;
    let ib = (ink.blue() * 255.0).round() as u8;
    let mut raw = resized.into_raw();
    for px in raw.as_chunks_mut::<4>().0 {
        let orig_a = f32::from(px[3]) / 255.0;
        if orig_a <= 0.0 {
            continue;
        }
        let luma = (0.299 * f32::from(px[0]) + 0.587 * f32::from(px[1]) + 0.114 * f32::from(px[2]))
            / 255.0;
        // The gear's violet end, its darkest, is at 0.38; the ring and the inner disc are at 0.08.
        let mask = ((luma - 0.14) / 0.18).clamp(0.0, 1.0);
        px[0] = ir;
        px[1] = ig;
        px[2] = ib;
        px[3] = (orig_a * mask * 255.0).round() as u8;
    }
    rgba_to_pixmap(raw, size, size)
}

/// Convert straight-alpha RGBA bytes into tiny-skia's premultiplied RGBA pixmap.
fn rgba_to_pixmap(mut rgba: Vec<u8>, w: u32, h: u32) -> Option<Pixmap> {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        if a < 255 {
            px[0] = ((u16::from(px[0]) * a + 127) / 255) as u8;
            px[1] = ((u16::from(px[1]) * a + 127) / 255) as u8;
            px[2] = ((u16::from(px[2]) * a + 127) / 255) as u8;
        }
    }
    Pixmap::from_vec(rgba, tiny_skia::IntSize::from_wh(w, h)?)
}

/// Minimal vinyl-inspired placeholder used when offline or when no artist photo is available.
fn placeholder_cover(size: u32, c: &CardColors) -> Pixmap {
    let mut pm = Pixmap::new(size, size).expect("placeholder pixmap");
    pm.fill(c.surface);

    let center = size as f32 * 0.5;
    let mut ring_paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    ring_paint.set_color(scale_alpha(c.ink, 0.14));
    let groove = Stroke {
        width: 3.0,
        ..Stroke::default()
    };
    for frac in [0.42_f32, 0.34, 0.26, 0.18] {
        if let Some(circle) = PathBuilder::from_circle(center, center, size as f32 * frac) {
            pm.stroke_path(&circle, &ring_paint, &groove, Transform::identity(), None);
        }
    }

    let mut label_paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    label_paint.set_color(c.accent);
    if let Some(label) = PathBuilder::from_circle(center, center, size as f32 * 0.12) {
        pm.fill_path(
            &label,
            &label_paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    let mut hole_paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    hole_paint.set_color(c.surface);
    if let Some(hole) = PathBuilder::from_circle(center, center, size as f32 * 0.03) {
        pm.fill_path(
            &hole,
            &hole_paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    pm
}

fn format_minutes(seconds: u64) -> String {
    if seconds > 0 && seconds < 60 {
        "< 1".to_owned()
    } else {
        format_commas((seconds + 30) / 60)
    }
}

fn format_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        let left = s.len() - i;
        if i > 0 && left.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn fit_size(
    fonts: &FontStack,
    text: &str,
    max_pt: f32,
    min_pt: f32,
    weight: f32,
    tracking: f32,
    max_width: f32,
) -> f32 {
    let w = fonts.measure(text, max_pt, weight, tracking);
    if w <= max_width || w <= 1.0 {
        max_pt
    } else {
        (max_pt * (max_width / w)).clamp(min_pt, max_pt)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    pixmap: &mut Pixmap,
    fonts: &FontStack,
    text: &str,
    x: f32,
    baseline_y: f32,
    size: f32,
    weight: f32,
    tracking: f32,
    color: Color,
) {
    let Some((path, _)) = fonts.build_path(text, size, weight, tracking) else {
        return;
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(color);
    pixmap.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::from_translate(x, baseline_y),
        None,
    );
}

fn opaque(c: Color32) -> Color {
    Color::from_rgba8(c.r(), c.g(), c.b(), 255)
}

fn scale_alpha(c: Color, alpha: f32) -> Color {
    Color::from_rgba(c.red(), c.green(), c.blue(), alpha.clamp(0.0, 1.0)).unwrap()
}

// ---------------------------------------------------------------------------------------------
// Vector typography over skrifa + tiny-skia
// ---------------------------------------------------------------------------------------------

struct FontStack {
    faces: Vec<FontRef<'static>>,
}

/// One glyph placed on a line that starts at the origin.
struct Placed {
    face: usize,
    glyph: GlyphId,
    x: f32,
    y: f32,
}

impl FontStack {
    /// The faces the UI starts with, and one for each other script the card's names are in.
    fn load(data: &CardData) -> Self {
        let mut faces = Vec::new();
        if let Ok(inter) = FontRef::new(theme::INTER_FONT) {
            faces.push(inter);
        }
        for &(_, bytes) in theme::system_cjk_fonts() {
            if let Some(face) = first_font(bytes) {
                faces.push(face);
            }
        }
        if let Some(emoji) = first_font(theme::NOTO_EMOJI_FONT) {
            faces.push(emoji);
        }
        let mut stack = Self { faces };
        let mut found = Vec::new();
        for ch in data
            .top_artists
            .iter()
            .chain(&data.top_songs)
            .flat_map(|name| name.chars())
        {
            // A rare letter can be missing from its script's font as well.
            if stack.resolve(ch).is_none()
                && let Some(face) = crate::script_fonts::face_for(ch)
                && !found.contains(&face)
            {
                found.push(face);
                stack.faces.extend(face.font());
            }
        }
        stack
    }

    fn has(&self, face: usize, ch: char) -> bool {
        self.faces[face]
            .charmap()
            .map(ch)
            .is_some_and(|glyph| glyph != GlyphId::NOTDEF)
    }

    fn resolve(&self, ch: char) -> Option<usize> {
        (0..self.faces.len()).find(|&face| self.has(face, ch))
    }

    /// `text` cut into stretches one face draws whole. A letter keeps its marks, and a space
    /// stays with the word before it, or an Arabic name would be shaped word by word.
    fn runs(&self, text: &str) -> Vec<(usize, String)> {
        let mut runs: Vec<(usize, String)> = Vec::new();
        let mut push = |face: usize, part: &str| match runs.last_mut() {
            Some((last, run)) if *last == face => run.push_str(part),
            _ => runs.push((face, part.to_owned())),
        };
        let mut before = None;
        for letter in text.graphemes(true) {
            // The shaper hides joiners and variation selectors, so no face needs to have them.
            let whole = |face: usize| {
                letter
                    .chars()
                    .filter(|c| !matches!(c, '\u{200C}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}'))
                    .all(|c| self.has(face, c))
            };
            let space = letter.chars().all(char::is_whitespace);
            let face = before
                .filter(|&face| space && whole(face))
                .or_else(|| (0..self.faces.len()).find(|&face| whole(face)));
            if let Some(face) = face {
                push(face, letter);
                before = Some(face);
                continue;
            }
            for ch in letter.chars() {
                if let Some(face) = self.resolve(ch) {
                    push(face, ch.encode_utf8(&mut [0; 4]));
                    before = Some(face);
                }
            }
        }
        runs
    }

    /// `text` in the order it is drawn, from the left: Arabic and Hebrew run the other way, the
    /// digits and Latin words among them do not. Each part says whether it reads from the right.
    fn drawn_order(&self, text: &str) -> Vec<(usize, String, bool)> {
        let bidi = BidiInfo::new(text, None);
        let mut parts = Vec::new();
        for line in &bidi.paragraphs {
            let (levels, stretches) = bidi.visual_runs(line, line.range.clone());
            for stretch in stretches {
                let from_right = levels[stretch.start].is_rtl();
                let mut runs = self.runs(&text[stretch]);
                if from_right {
                    runs.reverse();
                }
                parts.extend(runs.into_iter().map(|(face, run)| (face, run, from_right)));
            }
        }
        parts
    }

    /// Every glyph of `text`, and how wide the line is. Shaped as the app's own text is: letters
    /// placed one after another put Hindi vowel signs on the wrong side and leave Arabic
    /// backwards and unjoined.
    fn layout(&self, text: &str, size: f32, weight: f32, tracking_em: f32) -> (Vec<Placed>, f32) {
        let mut placed = Vec::new();
        let mut cursor = 0.0_f32;
        for (index, run, from_right) in self.drawn_order(text) {
            let face = &self.faces[index];
            let units = f32::from(face.head().map_or(1000, |head| head.units_per_em()));
            let scale = size / units;
            let instance = harfrust::ShaperInstance::from_variations(face, [("wght", weight)]);
            let data = harfrust::ShaperData::new(face);
            let shaper = data.shaper(face).instance(Some(&instance)).build();
            let mut buffer = harfrust::UnicodeBuffer::new();
            buffer.push_str(&run);
            buffer.set_direction(if from_right {
                harfrust::Direction::RightToLeft
            } else {
                harfrust::Direction::LeftToRight
            });
            buffer.guess_segment_properties();
            let shaped = shaper.shape(buffer, harfrust::ShapeOptions::new());
            let mut letter = None;
            for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                // Between letters only: a letter's marks move with it, and Arabic letters join.
                if letter != Some(info.cluster) && !from_right && !placed.is_empty() {
                    cursor += size * tracking_em;
                }
                letter = Some(info.cluster);
                placed.push(Placed {
                    face: index,
                    glyph: GlyphId::new(info.glyph_id),
                    x: cursor + pos.x_offset as f32 * scale,
                    y: pos.y_offset as f32 * scale,
                });
                cursor += pos.x_advance as f32 * scale;
            }
        }
        (placed, cursor)
    }

    fn measure(&self, text: &str, size: f32, weight: f32, tracking_em: f32) -> f32 {
        self.layout(text, size, weight, tracking_em).1
    }

    fn truncate(&self, text: &str, size: f32, weight: f32, tracking_em: f32, max_w: f32) -> String {
        if self.measure(text, size, weight, tracking_em) <= max_w {
            return text.to_owned();
        }
        // Cut between letters, never between one and its marks.
        let cuts: Vec<usize> = text.grapheme_indices(true).map(|(at, _)| at).collect();
        let cut = |letters: usize| format!("{}…", text[..cuts[letters]].trim_end());
        let mut lo = 0_usize;
        let mut hi = cuts.len() - 1;
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.measure(&cut(mid), size, weight, tracking_em) <= max_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        cut(lo)
    }

    /// Build a single `tiny_skia::Path` for `text` with left edge at x = 0 and baseline at y = 0.
    fn build_path(
        &self,
        text: &str,
        size: f32,
        weight: f32,
        tracking_em: f32,
    ) -> Option<(Path, Rect)> {
        let mut pen = SkiaPen {
            pb: PathBuilder::new(),
            x_off: 0.0,
            y_off: 0.0,
        };
        for placed in self.layout(text, size, weight, tracking_em).0 {
            let face = &self.faces[placed.face];
            let loc = face.axes().location([("wght", weight)]);
            if let Some(outline) = face.outline_glyphs().get(placed.glyph) {
                pen.x_off = placed.x;
                pen.y_off = placed.y;
                let settings = DrawSettings::unhinted(Size::new(size), &loc);
                let _ = outline.draw(settings, &mut pen);
            }
        }
        let path = pen.pb.finish()?;
        let bounds = path.bounds();
        Some((path, bounds))
    }
}

fn first_font(bytes: &'static [u8]) -> Option<FontRef<'static>> {
    match FileRef::new(bytes).ok()? {
        FileRef::Font(f) => Some(f),
        FileRef::Collection(c) => c.get(0).ok(),
    }
}

struct SkiaPen {
    pb: PathBuilder,
    x_off: f32,
    y_off: f32,
}

impl SkiaPen {
    /// Font outlines count upwards, the picture downwards.
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x_off + x, -(self.y_off + y))
    }
}

impl OutlinePen for SkiaPen {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.pb.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.pb.line_to(x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let ((cx0, cy0), (x, y)) = (self.at(cx0, cy0), self.at(x, y));
        self.pb.quad_to(cx0, cy0, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let ((cx0, cy0), (cx1, cy1)) = (self.at(cx0, cy0), self.at(cx1, cy1));
        let (x, y) = self.at(x, y);
        self.pb.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.pb.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(range: StatsRange) -> CardData {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let (headline, date_range) = range_heading(range, today);
        CardData {
            range,
            headline,
            date_range,
            top_artists: vec![
                "Chappell Roan".into(),
                "Daft Punk".into(),
                "Radiohead".into(),
                "Ado".into(),
                "Tame Impala".into(),
            ],
            top_songs: vec![
                "Good Luck, Babe!".into(),
                "Instant Crush (feat. Julian Casablancas)".into(),
                "Weird Fishes / Arpeggi".into(),
                "うっせぇわ".into(),
                "Let It Happen".into(),
            ],
            seconds: 53_623 * 60,
            plays: 14_820,
            top_artist_id: None,
            top_artist_name: Some("Chappell Roan".into()),
            cover_url: None,
        }
    }

    #[test]
    fn renders_valid_png_for_dark_and_light_palettes() {
        for palette in [Palette::dark(), Palette::light()] {
            for range in StatsRange::ALL {
                let png = render_png(&sample(range), &palette, None).expect("render wrapped PNG");
                assert!(png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
                let img = image::load_from_memory(&png).expect("decode rendered PNG");
                assert_eq!((img.width(), img.height()), (CARD_W, CARD_H));
            }
        }
    }

    #[test]
    fn the_stamp_keeps_the_whole_gear_solid_and_cuts_the_disc_away() {
        let ink = Color::from_rgba8(255, 255, 255, 255);
        let stamp = decode_monochrome_icon(APP_ICON_PNG, 128, ink).expect("decode the icon");
        let alpha = |x, y| stamp.pixel(x, y).unwrap().alpha();
        // The teal and violet teeth, the play button, then the dark disc above it.
        assert_eq!(alpha(27, 27), 255);
        assert_eq!(alpha(101, 101), 255);
        assert_eq!(alpha(64, 64), 255);
        assert_eq!(alpha(64, 40), 0);
    }

    #[test]
    fn range_headings_show_human_dates() {
        let dec2 = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        assert_eq!(
            range_heading(StatsRange::Today, dec2),
            ("TODAY".into(), Some("Dec 2, 2026".into()))
        );
        assert_eq!(
            range_heading(StatsRange::Week, dec2),
            ("THIS WEEK".into(), Some("Nov 30 – Dec 2, 2026".into()))
        );
        assert_eq!(
            range_heading(StatsRange::FourWeeks, dec2),
            ("LAST 4 WEEKS".into(), Some("Nov 4 – Dec 2, 2026".into()))
        );
        assert_eq!(
            range_heading(StatsRange::SixMonths, dec2),
            ("LAST 6 MONTHS".into(), Some("Jun 2 – Dec 2, 2026".into()))
        );
        assert_eq!(range_heading(StatsRange::Year, dec2), ("2026".into(), None));
        assert_eq!(
            range_heading(StatsRange::All, dec2),
            ("ALL TIME".into(), Some("Through Dec 2, 2026".into()))
        );

        let jan5 = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        assert_eq!(
            range_heading(StatsRange::FourWeeks, jan5),
            (
                "LAST 4 WEEKS".into(),
                Some("Dec 8, 2025 – Jan 5, 2026".into())
            )
        );
        let nov12 = NaiveDate::from_ymd_opt(2026, 11, 12).unwrap();
        assert_eq!(
            range_heading(StatsRange::Week, nov12),
            ("THIS WEEK".into(), Some("Nov 9 – 12, 2026".into()))
        );
    }

    #[test]
    fn formats_commas_and_short_minutes() {
        assert_eq!(format_commas(0), "0");
        assert_eq!(format_commas(999), "999");
        assert_eq!(format_commas(1_000), "1,000");
        assert_eq!(format_commas(53_623), "53,623");
        assert_eq!(format_commas(1_234_567), "1,234,567");
        assert_eq!(format_minutes(0), "0");
        assert_eq!(format_minutes(35), "< 1");
        assert_eq!(format_minutes(60), "1");
        assert_eq!(format_minutes(90), "2");
    }

    #[test]
    fn default_filenames_are_clean_slugs() {
        assert_eq!(
            default_filename(StatsRange::Today),
            "refryt-wrapped-today.png"
        );
        assert_eq!(
            default_filename(StatsRange::Week),
            "refryt-wrapped-this-week.png"
        );
        assert_eq!(
            default_filename(StatsRange::FourWeeks),
            "refryt-wrapped-4-weeks.png"
        );
        assert_eq!(
            default_filename(StatsRange::SixMonths),
            "refryt-wrapped-6-months.png"
        );
        assert_eq!(
            default_filename(StatsRange::All),
            "refryt-wrapped-all-time.png"
        );
    }

    /// Names in other scripts keep every letter, in one piece where one font has them.
    #[test]
    fn a_line_is_cut_only_where_the_font_changes() {
        let fonts = FontStack::load(&sample(StatsRange::Today));
        let runs = fonts.runs("Ado and Friends");
        assert_eq!(runs, [(0, "Ado and Friends".to_owned())]);
        let (placed, width) = fonts.layout("Ado", 32.0, 700.0, 0.0);
        assert_eq!(placed.len(), 3);
        assert!(placed.windows(2).all(|pair| pair[0].x < pair[1].x));
        assert!(width > placed[2].x);
    }

    /// An Arabic name reads from the right: its first letter is the last one across. Skipped
    /// where no font has the script.
    #[test]
    fn a_right_to_left_name_is_laid_out_from_the_right() {
        let name = "عمرو دياب";
        let mut data = sample(StatsRange::Today);
        data.top_artists = vec![name.into()];
        let fonts = FontStack::load(&data);
        if fonts.resolve('ع').is_none() {
            return;
        }
        let runs = fonts.runs(name);
        assert_eq!(runs.len(), 1, "the space must not split the name");
        let alone = |s: &str| fonts.layout(s, 32.0, 400.0, 0.0).0;
        let whole = alone(name);
        // The last word is drawn first, so its glyphs lead.
        let last_word: Vec<GlyphId> = alone("دياب").iter().map(|p| p.glyph).collect();
        let leading: Vec<GlyphId> = whole
            .iter()
            .map(|p| p.glyph)
            .take(last_word.len())
            .collect();
        assert_eq!(leading, last_word);
    }

    /// A stack with the fonts for `names`, or nothing where one of their letters has none.
    fn fonts_for(names: &[&str]) -> Option<FontStack> {
        let mut data = sample(StatsRange::Today);
        data.top_artists = names.iter().map(|name| (*name).to_owned()).collect();
        let fonts = FontStack::load(&data);
        names
            .iter()
            .flat_map(|name| name.chars())
            .all(|c| fonts.resolve(c).is_some())
            .then_some(fonts)
    }

    /// The words of a line as they stand from the left, each still spelled as it is read.
    fn words(fonts: &FontStack, text: &str) -> Vec<String> {
        fonts
            .drawn_order(text)
            .into_iter()
            .map(|(_, run, _)| run.trim().to_owned())
            .filter(|run| !run.is_empty())
            .collect()
    }

    /// A name in two directions keeps the order it is read in, its spaces, and its numbers.
    #[test]
    fn a_name_in_two_directions_keeps_its_order() {
        let names = ["عربي English", "أول - ثاني", "أغنية ٢٠٢٤", "Song أغنية"];
        let Some(fonts) = fonts_for(&names) else {
            return;
        };
        assert_eq!(words(&fonts, names[0]), ["English", "عربي"]);
        assert_eq!(words(&fonts, names[2]), ["٢٠٢٤", "أغنية"]);
        assert_eq!(words(&fonts, names[3]), ["Song", "أغنية"]);
        // The dash can come from either font, so the glyphs say where the words went.
        let glyphs = |s: &str| -> Vec<GlyphId> {
            let line = fonts.layout(s, 32.0, 400.0, 0.0).0;
            line.iter().map(|p| p.glyph).collect()
        };
        assert!(glyphs(names[1]).starts_with(&glyphs("ثاني")));
        assert!(glyphs(names[1]).ends_with(&glyphs("أول")));

        let width = |s: &str| fonts.measure(s, 32.0, 400.0, 0.0);
        let apart = width("عربي") + width("English");
        assert!(width(names[0]) > apart + 2.0, "the space was lost");
    }

    /// Too long a name ends in an ellipsis on the side it is read towards, and is cut between
    /// letters: a Hindi vowel sign is never left without its consonant, or the other way round.
    #[test]
    fn a_long_name_is_cut_between_letters() {
        let hindi = "नमस्ते दुनिया";
        if let Some(fonts) = fonts_for(&[hindi]) {
            let starts: Vec<usize> = hindi.grapheme_indices(true).map(|(at, _)| at).collect();
            let whole = fonts.measure(hindi, 32.0, 700.0, -0.01);
            for step in 1..20 {
                let room = whole * step as f32 / 20.0;
                let cut = fonts.truncate(hindi, 32.0, 700.0, -0.01, room);
                let kept = cut.strip_suffix('…').expect("an ellipsis");
                assert!(hindi.starts_with(kept));
                assert!(
                    starts.contains(&kept.len()) || hindi[kept.len()..].starts_with(' '),
                    "cut inside a letter: {cut}"
                );
            }
        }
        let arabic = "عمرو دياب";
        if let Some(fonts) = fonts_for(&[arabic]) {
            let room = fonts.measure(arabic, 32.0, 700.0, 0.0) * 0.8;
            let cut = fonts.truncate(arabic, 32.0, 700.0, 0.0, room);
            assert!(cut.ends_with('…'));
            assert_eq!(words(&fonts, &cut)[0], "…");
        }
        let fonts = FontStack::load(&sample(StatsRange::Today));
        assert_eq!(fonts.truncate("Ado", 32.0, 700.0, 0.0, 1.0), "…");
        assert_eq!(fonts.truncate("", 32.0, 700.0, 0.0, 1.0), "");
    }

    /// Joined letters stay joined, and marks stay on their letter, whatever the tracking.
    #[test]
    fn tracking_goes_between_letters_only() {
        let names = ["عمرو", "कि"];
        let Some(fonts) = fonts_for(&names) else {
            return;
        };
        for name in names {
            let width = |tracking| fonts.measure(name, 32.0, 400.0, tracking);
            assert!((width(-0.1) - width(0.0)).abs() < 0.01, "{name}");
        }
        assert!(fonts.measure("Ado", 32.0, 400.0, -0.1) < fonts.measure("Ado", 32.0, 400.0, 0.0));
    }
}
