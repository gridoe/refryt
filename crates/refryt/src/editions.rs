//! Versions of one release (the standard album, its deluxe, a remaster) gathered onto one card.
//! YouTube Music lists each as a release of its own and does not say they belong together, so they
//! are told by their titles, read against the rest of the shelf: where there is a "HABIBTI",
//! "HABIBTI (FOMO)" is a version of it, whatever the bracket says. Without the plain release
//! to go by, only an ending that names a version ("(Deluxe Edition)", "[Remastered]") is one.

use std::collections::{HashMap, HashSet};

use crate::model::{AlbumRef, Entry, Shelf};

/// Words that make the end of a title the name of a version even on their own.
const EDITION_WORDS: [&str; 22] = [
    "deluxe",
    "expanded",
    "extended",
    "edition",
    "édition",
    "edición",
    "edição",
    "version",
    "versión",
    "remaster",
    "remastered",
    "anniversary",
    "bonus",
    "explicit",
    "clean",
    "reissue",
    "instrumental",
    "instrumentals",
    "acoustic",
    "remix",
    "remixes",
    "mix",
];

/// Words that make the end of a title another release in a series, not a version: "FINAL
/// (Vol.2)", "Weezer (Blue Album)".
const SERIES_WORDS: [&str; 16] = [
    "vol",
    "volume",
    "volumen",
    "part",
    "pt",
    "parte",
    "partie",
    "teil",
    "chapter",
    "capítulo",
    "disc",
    "disk",
    "act",
    "book",
    "episode",
    "album",
];

/// Words that make an ending a recording of its own: a live album is not a version of the
/// studio one.
const OTHER_RECORDING_WORDS: [&str; 2] = ["live", "unplugged"];

/// What may stand between a release's name and its version's: "Relapse: Refill".
const SEPARATORS: [&str; 6] = [": ", " - ", " – ", " — ", " + ", " | "];

/// One version of a release: what to call it beside the others, and the release itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edition {
    pub label: String,
    pub entry: Entry,
}

/// A shelf with each release's versions behind one card.
pub struct Grouped {
    /// The shelf as it is laid out: one item per card, the standard version where there is one.
    pub shelf: Shelf,
    /// Each card's versions, the one it shows first; empty for a card that has only the one.
    pub editions: Vec<Vec<Edition>>,
}

fn words(text: &str) -> impl Iterator<Item = String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
}

fn is_edition(text: &str) -> bool {
    words(text).any(|w| EDITION_WORDS.contains(&w.as_str()))
}

/// Whether an ending numbers a release in a series: "Vol. 2", "Part II", "3".
fn is_series(text: &str) -> bool {
    words(text).any(|w| {
        SERIES_WORDS.contains(&w.trim_end_matches(|c: char| c.is_ascii_digit())) && !w.is_empty()
    }) || words(text)
        .all(|w| w.chars().all(|c| c.is_ascii_digit()) || w.chars().all(|c| "ivx".contains(c)))
}

fn is_other_recording(text: &str) -> bool {
    words(text).any(|w| OTHER_RECORDING_WORDS.contains(&w.as_str()))
}

/// A name with case, spacing and punctuation left out, to compare by.
fn folded(name: &str) -> String {
    let plain: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    // A name all of symbols ("÷", "+") is itself.
    if plain.is_empty() {
        name.trim().to_owned()
    } else {
        plain
    }
}

/// The bracketed end of `title`, as what is before it and what is inside.
fn bracketed_end(title: &str) -> Option<(&str, &str)> {
    let (open, close) = match title.chars().next_back()? {
        ')' => ('(', ')'),
        ']' => ('[', ']'),
        _ => return None,
    };
    let mut depth = 0usize;
    for (at, ch) in title.char_indices().rev() {
        if ch == close {
            depth += 1;
        } else if ch == open {
            depth -= 1;
            if depth == 0 {
                return Some((title[..at].trim_end(), &title[at + 1..title.len() - 1]));
            }
        }
    }
    None
}

/// `title` without the brackets that only credit guests: "LOYAL (feat. Drake) [Remix]" is a
/// remix of "LOYAL".
fn without_guests(title: &str) -> String {
    let mut out = title.trim().to_owned();
    for open in ["(", "["] {
        for credit in ["feat", "ft.", "with ", "w/"] {
            let lower = out.to_ascii_lowercase();
            let Some(start) = lower.find(&format!("{open}{credit}")).filter(|at| *at > 0) else {
                continue;
            };
            // To the bracket that closes this one.
            let mut depth = 0usize;
            let end = out[start..].char_indices().find_map(|(i, ch)| {
                match ch {
                    '(' | '[' => depth += 1,
                    ')' | ']' => depth = depth.saturating_sub(1),
                    _ => {}
                }
                (depth == 0).then_some(start + i + 1)
            });
            if let Some(end) = end {
                out = format!("{} {}", out[..start].trim_end(), out[end..].trim_start())
                    .trim()
                    .to_owned();
            }
        }
    }
    out
}

fn has_guests(title: &str) -> bool {
    without_guests(title) != title.trim()
}

/// The ways `title` may be a shorter name and an ending after it, the longest name of each kind
/// first.
fn cuts(title: &str) -> Vec<(&str, &str)> {
    let mut out: Vec<(&str, &str)> = bracketed_end(title).into_iter().collect();
    let mut at_separators: Vec<(usize, usize)> = SEPARATORS
        .iter()
        .flat_map(|sep| title.match_indices(sep).map(|(at, _)| (at, sep.len())))
        .collect();
    at_separators.sort_unstable_by(|a, b| b.cmp(a));
    out.extend(
        at_separators
            .into_iter()
            .map(|(at, len)| (title[..at].trim_end(), &title[at + len..])),
    );
    // With nothing between the two ("For All The Dogs Scary Hours Edition"), the ending has to
    // say it is a version: "Enrique Iglesias" is not one of "Enrique".
    out.extend(
        title
            .rmatch_indices(' ')
            .map(|(at, _)| (title[..at].trim_end(), &title[at + 1..]))
            .filter(|(_, end)| is_edition(end)),
    );
    // Never inside a bracket, which would leave its opening on the name.
    let whole = |name: &str| name.matches(['(', '[']).count() == name.matches([')', ']']).count();
    out.retain(|(name, end)| {
        !name.is_empty()
            && !is_series(end)
            && !is_other_recording(end)
            && (whole(name) || !whole(title))
    });
    out
}

/// The release `title` is a version of, folded, and what it calls itself beside it (nothing, for
/// the release itself). `known` has every title on the shelf, folded.
fn origin(title: &str, known: &HashSet<String>) -> (String, Option<String>) {
    let mut name = title;
    let mut tags: Vec<&str> = Vec::new();
    // Every step takes at least a character off, so this ends.
    loop {
        let own = folded(name);
        let cuts = cuts(name);
        let of_known = cuts.iter().find(|(before, _)| {
            let before = folded(before);
            before != own && known.contains(&before)
        });
        // Only a bracket or a dash is taken at its word: a bare ending could start anywhere.
        let named = || {
            cuts.iter().find(|(before, end)| {
                is_edition(end) && !name[before.len()..].trim_start().starts_with(end)
            })
        };
        // "Abbey Road Super Deluxe Edition", said without either.
        let bare = || {
            [
                " super deluxe edition",
                " super deluxe",
                " deluxe edition",
                " deluxe version",
                " expanded edition",
                " deluxe",
            ]
            .iter()
            .find_map(|ending| {
                let at = name
                    .len()
                    .checked_sub(ending.len())
                    .filter(|at| *at > 0 && name.is_char_boundary(*at))?;
                name[at..]
                    .eq_ignore_ascii_case(ending)
                    .then(|| (name[..at].trim_end(), name[at..].trim_start()))
            })
        };
        match of_known.or_else(named).copied().or_else(bare) {
            Some((before, end)) => {
                tags.push(end.trim());
                name = before;
            }
            None => break,
        }
    }
    // Taken off from the end, read from the front.
    tags.reverse();
    let label = tags
        .iter()
        .flat_map(|tag| label_parts(tag))
        .collect::<Vec<_>>()
        .join(", ");
    (folded(name), (!tags.is_empty()).then_some(label))
}

/// "Side B (Deluxe Edition)" as "Side B" and "Deluxe".
fn label_parts(tag: &str) -> Vec<&str> {
    match bracketed_end(tag) {
        Some((before, inside)) if !before.is_empty() => {
            let mut parts = label_parts(before);
            parts.push(short_label(inside.trim()));
            parts
        }
        _ => vec![short_label(tag)],
    }
}

/// "Deluxe Edition" as "Deluxe": there is little room on a cover.
fn short_label(tag: &str) -> &str {
    const EDITION: &str = " edition";
    match tag.len().checked_sub(EDITION.len()) {
        Some(at)
            if at > 0 && tag.is_char_boundary(at) && tag[at..].eq_ignore_ascii_case(EDITION) =>
        {
            &tag[..at]
        }
        _ => tag,
    }
}

/// A release's kind, and whose it is where the shelf says. An artist's own page puts the kind in
/// the artist's place, everything there being theirs.
fn kind_and_artist(album: &AlbumRef) -> (&str, &str) {
    match &album.kind {
        Some(kind) => (kind, &album.artist),
        None if matches!(
            album.artist.as_str(),
            "Album" | "Single" | "EP" | "Compilation"
        ) =>
        {
            (&album.artist, "")
        }
        None => ("Album", &album.artist),
    }
}

/// Whether releases of these kinds may be versions of each other. A single often shares its
/// album's name and is not one of it; an EP of remixes goes with either.
fn kinds_agree(a: &str, b: &str) -> bool {
    a == "EP" || b == "EP" || (a == "Single") == (b == "Single")
}

struct Member<'a> {
    at: usize,
    kind: &'a str,
    year: Option<i32>,
    /// What its title calls the version; `None` for the release itself.
    label: Option<String>,
}

/// Whether a version from `member` can belong to the group `head` leads, going by the years.
/// A release does not come out years after its own deluxe. Under a self-titled name, where
/// several albums share one title, only the neighbouring years will do.
fn years_allow(head: &Member, member: &Member, self_titled: bool) -> bool {
    match (head.year, member.year) {
        (Some(h), Some(m)) if self_titled => h.abs_diff(m) <= 1,
        (Some(h), Some(m)) => head.label.is_some() || h <= m + 1,
        _ => !self_titled,
    }
}

/// Gather `shelf`'s releases by what they are versions of, each group where its first was.
/// `artist` is whose page it is. `None` when every release stands alone.
pub fn group(shelf: &Shelf, artist: &str) -> Option<Grouped> {
    let self_titled = folded(artist);
    let albums: Vec<(usize, &AlbumRef, String)> = shelf
        .items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| match item {
            Entry::Album(a) => Some((i, a, without_guests(&a.title))),
            _ => None,
        })
        .collect();
    let mut known: HashMap<&str, HashSet<String>> = HashMap::new();
    for (_, album, title) in &albums {
        known
            .entry(kind_and_artist(album).1)
            .or_default()
            .insert(folded(title));
    }

    let mut groups: Vec<Vec<Member>> = Vec::with_capacity(shelf.items.len());
    let mut by_name: HashMap<(&str, String), Vec<usize>> = HashMap::new();
    let mut versions = Vec::new();
    // The releases themselves first, so their versions have them to go to.
    for (at, album, title) in &albums {
        let (kind, artist) = kind_and_artist(album);
        let year = album.year.as_deref().and_then(|y| y.parse().ok());
        let (name, label) = origin(title, &known[artist]);
        let member = Member {
            at: *at,
            kind,
            year,
            label,
        };
        if member.label.is_some() {
            versions.push(((artist, name), member));
            continue;
        }
        // Two under the very same name are one only if they are alike and came out the same
        // year: some artists name several albums after themselves.
        let same_name = by_name.entry((artist, name)).or_default();
        match same_name
            .iter()
            .copied()
            .find(|&g| groups[g][0].kind == kind && groups[g][0].year == year)
        {
            Some(g) => groups[g].push(member),
            None => {
                same_name.push(groups.len());
                groups.push(vec![member]);
            }
        }
    }
    for (name, member) in versions {
        let same_name = by_name.entry(name.clone()).or_default();
        // Of several albums by one name, the one it came out closest to.
        let years_apart = |g: usize| match (groups[g][0].year, member.year) {
            (Some(a), Some(b)) => a.abs_diff(b),
            _ => u32::MAX,
        };
        let home = same_name
            .iter()
            .copied()
            .filter(|&g| groups[g].iter().all(|m| kinds_agree(m.kind, member.kind)))
            .filter(|&g| years_allow(&groups[g][0], &member, name.1 == self_titled))
            .min_by_key(|&g| years_apart(g));
        match home {
            Some(g) => groups[g].push(member),
            None => {
                same_name.push(groups.len());
                groups.push(vec![member]);
            }
        }
    }
    if groups.iter().all(|g| g.len() == 1) {
        return None;
    }
    let others = shelf
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| !matches!(item, Entry::Album(_)));
    groups.extend(others.map(|(at, _)| {
        vec![Member {
            at,
            kind: "",
            year: None,
            label: None,
        }]
    }));
    groups.sort_by_key(|g| g.iter().map(|m| m.at).min());

    let mut items = Vec::with_capacity(groups.len());
    let mut editions = Vec::with_capacity(groups.len());
    for mut members in groups {
        // The plain release leads, ahead of one under the same name that credits a guest.
        members.sort_by_key(|m| match &shelf.items[m.at] {
            Entry::Album(a) => (m.label.is_some(), m.label.is_none() && has_guests(&a.title)),
            _ => (false, false),
        });
        items.push(shelf.items[members[0].at].clone());
        editions.push(if members.len() > 1 {
            labelled(shelf, members)
        } else {
            Vec::new()
        });
    }
    Some(Grouped {
        shelf: Shelf {
            title: shelf.title.clone(),
            strapline: shelf.strapline.clone(),
            items,
            more_params: shelf.more_params.clone(),
            more_browse_id: shelf.more_browse_id.clone(),
            expanded: shelf.expanded,
        },
        editions,
    })
}

/// A group's members under names that tell them apart.
fn labelled(shelf: &Shelf, members: Vec<Member>) -> Vec<Edition> {
    let mut out: Vec<Edition> = Vec::with_capacity(members.len());
    for m in members {
        let standard = if m.kind == "Single" {
            "Original"
        } else {
            "Standard"
        };
        let name = m.label.unwrap_or_else(|| standard.to_owned());
        let taken = |label: &str| out.iter().any(|v| v.label == label);
        let mut label = name.clone();
        // A second "Original" that credits a guest is told by its title.
        if taken(&label) && has_guests(shelf.items[m.at].title()) {
            label = shelf.items[m.at].title().to_owned();
        }
        if taken(&label)
            && let Some(y) = m.year
        {
            label = format!("{name} {y}");
        }
        let mut n = 2;
        while taken(&label) {
            label = format!("{name} ({n})");
            n += 1;
        }
        out.push(Edition {
            label,
            entry: shelf.items[m.at].clone(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{group, without_guests};
    use crate::model::{AlbumRef, Entry, Shelf};

    fn shelf(albums: &[(&str, &str, &str)]) -> Shelf {
        Shelf {
            title: "Albums".to_owned(),
            strapline: None,
            items: albums
                .iter()
                .map(|(title, year, kind)| {
                    Entry::Album(AlbumRef {
                        id: format!("{title}-{year}-{kind}"),
                        title: (*title).to_owned(),
                        artist: "Someone".to_owned(),
                        year: Some((*year).to_owned()),
                        kind: Some((*kind).to_owned()),
                        thumbnail: None,
                    })
                })
                .collect(),
            more_params: None,
            more_browse_id: None,
            expanded: false,
        }
    }

    /// Each card as its title and its versions, in one line.
    fn cards(albums: &[(&str, &str, &str)]) -> Vec<String> {
        let Some(g) = group(&shelf(albums), "Someone") else {
            return albums
                .iter()
                .map(|(title, ..)| (*title).to_owned())
                .collect();
        };
        g.shelf
            .items
            .iter()
            .zip(&g.editions)
            .map(|(item, eds)| {
                let labels: Vec<&str> = eds.iter().map(|e| e.label.as_str()).collect();
                if labels.is_empty() {
                    item.title().to_owned()
                } else {
                    format!("{}: {}", item.title(), labels.join(" / "))
                }
            })
            .collect()
    }

    /// Titles as the services have them.
    #[test]
    fn whatever_follows_a_known_title_is_a_version_of_it() {
        let album = |title, year| (title, year, "Album");
        assert_eq!(
            cards(&[
                album("HABIBTI (FOMO)", "2026"),
                album("ICEMAN", "2026"),
                album("HABIBTI", "2026"),
                album("For All The Dogs Scary Hours Edition", "2023"),
                (
                    "For All The Dogs Scary Hours Edition (Instrumental)",
                    "2023",
                    "EP"
                ),
                album("For All The Dogs", "2023"),
                album("SEX AND LOVE", "2014"),
                album("SEX AND LOVE (BONUS TRACKS & REMIXES)", "2014"),
                album("THE TORTURED POETS DEPARTMENT: THE ANTHOLOGY", "2024"),
                album("THE TORTURED POETS DEPARTMENT", "2024"),
                album("The Life of a Showgirl + Acoustic Collection", "2025"),
                album("The Life of a Showgirl", "2025"),
                album("Music To Be Murdered By - Side B (Deluxe Edition)", "2020"),
                album("Music To Be Murdered By", "2020"),
                album(
                    "The Death of Slim Shady (Coup De Grâce): Expanded Mourner’s Edition",
                    "2024"
                ),
                album("The Death of Slim Shady (Coup De Grâce)", "2024"),
            ]),
            [
                "HABIBTI: Standard / FOMO",
                "ICEMAN",
                "For All The Dogs: Standard / Scary Hours / Scary Hours, Instrumental",
                "SEX AND LOVE: Standard / BONUS TRACKS & REMIXES",
                "THE TORTURED POETS DEPARTMENT: Standard / THE ANTHOLOGY",
                "The Life of a Showgirl: Standard / Acoustic Collection",
                "Music To Be Murdered By: Standard / Side B, Deluxe",
                "The Death of Slim Shady (Coup De Grâce): Standard / Expanded Mourner’s",
            ]
        );
    }

    #[test]
    fn versions_are_known_without_the_release_itself() {
        assert_eq!(
            cards(&[
                ("Take Care (Deluxe)", "2011", "Album"),
                ("Take Care (Deluxe Version)", "2011", "Album"),
                ("Night Drive Super Deluxe Edition", "2020", "Album"),
                ("NIGHT DRIVE - Remastered", "2024", "Album"),
                ("1989 (Taylor's Version) [Deluxe]", "2023", "Album"),
                ("1989 (Taylor’s Version)", "2023", "Album"),
            ]),
            [
                "Take Care (Deluxe): Deluxe / Deluxe Version",
                "Night Drive Super Deluxe Edition: Super Deluxe / Remastered",
                "1989 (Taylor's Version) [Deluxe]: Taylor's Version, Deluxe / Taylor’s Version",
            ]
        );
    }

    #[test]
    fn different_releases_stay_apart() {
        let apart = [
            // A series, not versions, even beside the plain name.
            ("FINAL (Vol.2)", "2024", "Album"),
            ("FINAL (Vol.1)", "2021", "Album"),
            ("FINAL", "2020", "Album"),
            ("FINAL: Part II", "2025", "Album"),
            // One name starting with another.
            ("Enrique", "1999", "Album"),
            ("Enrique Iglesias", "1995", "Album"),
            ("Enrique Iglesias Canta Italiano", "1996", "Album"),
            // Several albums under one name, and a single that shares it.
            ("Weezer", "2001", "Album"),
            ("Weezer", "1994", "Album"),
            ("Weezer (Blue Album)", "1994", "Album"),
            ("Weezer (Remix)", "1994", "Single"),
            ("Deluxe", "2001", "Album"),
            ("(Deluxe)", "2002", "Album"),
            ("Broken)", "2002", "Album"),
            ("÷", "2017", "Album"),
            ("+", "2011", "Album"),
        ];
        assert_eq!(cards(&apart), apart.map(|(title, ..)| title));
    }

    #[test]
    fn a_version_goes_to_the_album_of_its_time() {
        assert_eq!(
            cards(&[
                ("Weezer", "2001", "Album"),
                ("Weezer", "1994", "Album"),
                ("Weezer (Deluxe)", "1995", "Album"),
            ]),
            ["Weezer", "Weezer: Standard / Deluxe"]
        );
    }

    #[test]
    fn guests_do_not_make_a_version() {
        assert_eq!(
            without_guests("LOYAL (feat. Drake and Bad Bunny) [Remix]"),
            "LOYAL [Remix]"
        );
        assert_eq!(
            without_guests("I Don't Dance (Without You) [with Enrique Iglesias]"),
            "I Don't Dance (Without You)"
        );
        assert_eq!(
            cards(&[
                (
                    "LOYAL (feat. Drake and Bad Bunny) [Remix]",
                    "2020",
                    "Single"
                ),
                ("LOYAL (feat. Drake)", "2019", "Single"),
                ("Lover (Live From Paris)", "2020", "Single"),
                ("Lover", "2019", "Album"),
            ]),
            [
                "LOYAL (feat. Drake): Original / Remix",
                "Lover (Live From Paris)",
                "Lover"
            ]
        );
    }

    #[test]
    fn an_artists_own_page_groups_the_same() {
        // There the kind stands where the artist's name was.
        let mut s = shelf(&[
            ("HABIBTI (FOMO)", "2026", "Album"),
            ("HABIBTI", "2026", "Album"),
            ("HABIBTI", "2026", "Single"),
        ]);
        for item in &mut s.items {
            if let Entry::Album(a) = item {
                a.artist = a.kind.take().unwrap_or_default();
            }
        }
        let g = group(&s, "Someone").expect("versions");
        assert_eq!(g.editions.iter().map(Vec::len).collect::<Vec<_>>(), [2, 0]);
    }

    #[test]
    fn versions_of_one_name_are_told_apart() {
        assert_eq!(
            cards(&[
                ("Night Drive (Deluxe)", "2022", "Album"),
                ("Night Drive (Deluxe)", "2020", "Album"),
                ("Night Drive", "2020", "Album"),
                ("Night Drive", "2020", "Album"),
            ]),
            ["Night Drive: Standard / Standard 2020 / Deluxe / Deluxe 2020"]
        );
    }

    /// The shape an artist page sends: no artist on the card, the kind and year beside it.
    fn artists_page(artist: &str, albums: &[(&str, &str, &str)]) -> Vec<String> {
        let mut s = shelf(albums);
        for item in &mut s.items {
            if let Entry::Album(a) = item {
                a.artist = String::new();
            }
        }
        let Some(g) = group(&s, artist) else {
            return albums
                .iter()
                .map(|(title, ..)| (*title).to_owned())
                .collect();
        };
        g.shelf
            .items
            .iter()
            .zip(&g.editions)
            .map(|(item, eds)| match eds.len() {
                0 => item.title().to_owned(),
                n => format!("{} ({n})", item.title()),
            })
            .collect()
    }

    #[test]
    fn a_self_titled_artists_albums_stay_apart() {
        let apart = [
            ("Weezer", "2026", "Album"),
            ("Weezer (Black Album)", "2019", "Album"),
            ("Weezer (Teal Album)", "2019", "Album"),
            ("Weezer (Deluxe Edition)", "2008", "Album"),
            ("Weezer (Red Album International Version)", "2008", "Album"),
            ("Weezer (Deluxe Edition / Blue Album)", "2004", "Album"),
            ("Weezer (Blue Album)", "1994", "Album"),
        ];
        assert_eq!(
            artists_page("Weezer", &apart),
            apart.map(|(title, ..)| title)
        );
        // The same year or the next is the same record.
        assert_eq!(
            artists_page(
                "Weezer",
                &[
                    ("Weezer (Deluxe)", "2002", "Album"),
                    ("Weezer", "2001", "Album")
                ]
            ),
            ["Weezer (2)"]
        );
    }

    #[test]
    fn live_recordings_stay_apart() {
        let apart = [
            (
                "Hail to the Thief (Live Recordings 2003-2009)",
                "2025",
                "Album",
            ),
            ("Hail To the Thief", "2003", "Album"),
            (
                "Dancing In The Flames (Live from São Paulo)",
                "2024",
                "Single",
            ),
            ("Dancing In The Flames", "2024", "Single"),
            ("In Rainbows (Disk 2)", "2007", "Album"),
            ("In Rainbows", "2007", "Album"),
            ("folklore: the escapism chapter", "2020", "EP"),
            ("folklore", "2020", "Album"),
        ];
        assert_eq!(
            artists_page("Radiohead", &apart),
            apart.map(|(title, ..)| title)
        );
    }

    #[test]
    fn a_release_is_not_a_version_of_one_that_came_later() {
        let apart = [
            ("Night Drive", "2020", "Album"),
            ("Night Drive (Deluxe)", "2008", "Album"),
        ];
        assert_eq!(
            artists_page("Someone", &apart),
            apart.map(|(title, ..)| title)
        );
    }

    #[test]
    fn the_plain_release_leads_one_with_a_guest() {
        assert_eq!(
            cards(&[
                ("All My Songs (feat. AJR)", "2021", "Single"),
                ("All My Songs", "2021", "Single"),
            ]),
            ["All My Songs: Original / All My Songs (feat. AJR)"]
        );
    }

    #[test]
    fn youtube_shaped_versions_share_a_card() {
        assert_eq!(
            artists_page(
                "Taylor Swift",
                &[
                    ("The Life of a Showgirl: The Encore", "2026", "Album"),
                    (
                        "The Life of a Showgirl + Acoustic Collection",
                        "2025",
                        "Album"
                    ),
                    ("The Life of a Showgirl", "2025", "Album"),
                    (
                        "THE TORTURED POETS DEPARTMENT | TS The Eras Tour Setlist",
                        "2024",
                        "Album"
                    ),
                    ("THE TORTURED POETS DEPARTMENT", "2024", "Album"),
                    ("Midnights (The Til Dawn Edition)", "2023", "Album"),
                    ("Midnights", "2022", "Album"),
                    ("Red (Deluxe Edition)", "2012", "Album"),
                    ("Red", "2012", "Album"),
                    ("Taylor Swift", "2006", "Album"),
                ]
            ),
            [
                "The Life of a Showgirl (3)",
                "THE TORTURED POETS DEPARTMENT (2)",
                "Midnights (2)",
                "Red (2)",
                "Taylor Swift",
            ]
        );
    }
}
