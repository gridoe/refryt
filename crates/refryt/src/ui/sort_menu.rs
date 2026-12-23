//! The sort menu of a list of songs: "Sort by", with a row for each thing it can be ordered by, and
//! on a playlist "View as", for how its rows are drawn.

use crate::app::{PlaylistSort, SortColumn};
use crate::icons::Icon;
use crate::theme::Palette;
use crate::widgets::{self, Hint as _, MenuGroup};

/// The menu `button` opens. `sort` is the order in use, or `None` for a list with no order to
/// choose; `compact` the view in use, or `None` for a list with only one. Returns the order and
/// the view picked this frame. Picking the order in use turns it round.
pub(crate) fn show(
    ui: &egui::Ui,
    palette: &Palette,
    id: egui::Id,
    button: &egui::Response,
    sort: Option<PlaylistSort>,
    compact: Option<bool>,
) -> (Option<PlaylistSort>, Option<bool>) {
    let mut groups = Vec::new();
    if let Some(current) = sort {
        let rows = SortColumn::ALL.map(|column| {
            let chosen = column.orders().contains(&current);
            (icon(column, current), column.label(current), chosen)
        });
        groups.push(MenuGroup {
            title: "Sort by",
            rows: rows.to_vec(),
        });
    }
    if let Some(compact) = compact {
        groups.push(MenuGroup {
            title: "View as",
            rows: vec![
                (Icon::List, "List", !compact),
                (Icon::AlignJustify, "Compact", compact),
            ],
        });
    }
    button.clone().hint(match (sort, compact) {
        (Some(_), Some(_)) => "Sort and view",
        (Some(_), None) => "Sort",
        _ => "View",
    });
    let picked = widgets::grouped_menu(ui, palette, id, button, &groups, "Reverse order");
    match (sort, picked) {
        (Some(current), Some((0, i))) => (Some(SortColumn::ALL[i].picked(current)), None),
        (_, Some((_, i))) => (None, Some(i == 1)),
        (_, None) => (None, None),
    }
}

fn icon(column: SortColumn, current: PlaylistSort) -> Icon {
    match column {
        SortColumn::Own => Icon::ListMusic,
        SortColumn::Title if current == PlaylistSort::TitleDesc => Icon::ArrowDownZA,
        SortColumn::Title => Icon::ArrowDownAZ,
        SortColumn::Artist => Icon::MicVocal,
        SortColumn::Album => Icon::Disc3,
        SortColumn::Duration => Icon::Timer,
    }
}
