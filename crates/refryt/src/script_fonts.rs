//! Fonts for the scripts Inter does not cover, found on the system when one first shows up.
//!
//! Song titles come in every script there is, and the fonts for them are far too big to bundle.
//! Every desktop has them, though not at a path that can be written down: Linux distributions
//! each keep them somewhere else, and inside a Flatpak the system's own sit under
//! `/run/host/fonts`. So on Linux fontconfig is asked, which always knows. Windows and macOS
//! ship theirs at fixed paths.
//!
//! Looked up on demand rather than at startup: a font costs a file lookup and a parse, and most
//! people never see more than one or two of these scripts. [`ScriptFonts`] reads the text of
//! each frame, and the first character of a script nothing registered can draw starts the
//! lookup on another thread. Until it lands that text shows the boxes it would have shown anyway.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use egui::epaint::Shape;
use egui::epaint::text::{FontData, FontInsert, FontPriority, InsertFontFamily, VariationCoords};
use skrifa::MetadataProvider as _;

use crate::theme;

/// A writing system and where its font is found.
struct Script {
    /// A character every font for the script has.
    sample: char,
    ranges: &'static [(u32, u32)],
    /// What fontconfig is asked for: the family that sits best beside Inter, and the language
    /// that picks a stand-in when it is not installed.
    #[cfg_attr(any(target_os = "windows", target_os = "macos"), allow(dead_code))]
    family: &'static str,
    #[cfg_attr(any(target_os = "windows", target_os = "macos"), allow(dead_code))]
    lang: &'static str,
    /// File names in `C:\Windows\Fonts`, best first.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    windows: &'static [&'static str],
    /// Paths under `/System/Library/Fonts`, best first.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    macos: &'static [&'static str],
}

/// Covers most scripts at one weight; the last resort on every Mac.
const ARIAL_UNICODE: &str = "Supplemental/Arial Unicode.ttf";

/// Chinese characters, kana and hangul are three entries, as a font can have one without the
/// others. Japanese is asked for first, to match the faces [`theme::system_cjk_fonts`] loads.
const SCRIPTS: &[Script] = &[
    Script {
        sample: '漢',
        // With the punctuation and the full-width forms that go with them.
        ranges: &[
            (0x3000, 0x303F),
            (0x3400, 0x4DBF),
            (0x4E00, 0x9FFF),
            (0xF900, 0xFAFF),
            (0xFF00, 0xFF65),
            (0x20000, 0x323AF),
        ],
        family: "Noto Sans CJK JP",
        lang: "ja",
        windows: &["msyh.ttc", "simsun.ttc", "YuGothM.ttc"],
        macos: &["Hiragino Sans GB.ttc", "STHeiti Light.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'の',
        ranges: &[(0x3040, 0x30FF), (0x31F0, 0x31FF), (0xFF66, 0xFF9F)],
        family: "Noto Sans CJK JP",
        lang: "ja",
        windows: &["YuGothM.ttc", "meiryo.ttc", "msgothic.ttc"],
        macos: &["ヒラギノ角ゴシック W3.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: '한',
        ranges: &[(0x1100, 0x11FF), (0x3130, 0x318F), (0xAC00, 0xD7AF)],
        family: "Noto Sans CJK KR",
        lang: "ko",
        windows: &["malgun.ttf", "gulim.ttc"],
        macos: &["AppleSDGothicNeo.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'क',
        ranges: &[(0x0900, 0x097F), (0xA8E0, 0xA8FF)],
        family: "Noto Sans Devanagari",
        lang: "hi",
        windows: &["Nirmala.ttc", "Nirmala.ttf", "mangal.ttf"],
        macos: &["Kohinoor.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'ক',
        ranges: &[(0x0980, 0x09FF)],
        family: "Noto Sans Bengali",
        lang: "bn",
        windows: &["Nirmala.ttc", "Nirmala.ttf", "vrinda.ttf"],
        macos: &["KohinoorBangla.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'ਕ',
        ranges: &[(0x0A00, 0x0A7F)],
        family: "Noto Sans Gurmukhi",
        lang: "pa",
        windows: &["Nirmala.ttc", "Nirmala.ttf", "raavi.ttf"],
        macos: &[
            "MuktaMahee.ttc",
            "Supplemental/Gurmukhi Sangam MN.ttc",
            ARIAL_UNICODE,
        ],
    },
    Script {
        sample: 'ક',
        ranges: &[(0x0A80, 0x0AFF)],
        family: "Noto Sans Gujarati",
        lang: "gu",
        windows: &["Nirmala.ttc", "Nirmala.ttf", "shruti.ttf"],
        macos: &["KohinoorGujarati.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'କ',
        ranges: &[(0x0B00, 0x0B7F)],
        family: "Noto Sans Oriya",
        lang: "or",
        windows: &["Nirmala.ttc", "Nirmala.ttf", "kalinga.ttf"],
        macos: &["NotoSansOriya.ttc", "Supplemental/Oriya Sangam MN.ttc"],
    },
    Script {
        sample: 'க',
        ranges: &[(0x0B80, 0x0BFF)],
        family: "Noto Sans Tamil",
        lang: "ta",
        windows: &["Nirmala.ttc", "Nirmala.ttf", "latha.ttf"],
        macos: &["Supplemental/Tamil Sangam MN.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'క',
        ranges: &[(0x0C00, 0x0C7F)],
        family: "Noto Sans Telugu",
        lang: "te",
        windows: &["Nirmala.ttc", "Nirmala.ttf", "gautami.ttf"],
        macos: &["KohinoorTelugu.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'ಕ',
        ranges: &[(0x0C80, 0x0CFF)],
        family: "Noto Sans Kannada",
        lang: "kn",
        windows: &["Nirmala.ttc", "Nirmala.ttf", "tunga.ttf"],
        macos: &["NotoSansKannada.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'ക',
        ranges: &[(0x0D00, 0x0D7F)],
        family: "Noto Sans Malayalam",
        lang: "ml",
        windows: &["Nirmala.ttc", "Nirmala.ttf", "kartika.ttf"],
        macos: &["Supplemental/Malayalam Sangam MN.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'ක',
        ranges: &[(0x0D80, 0x0DFF)],
        family: "Noto Sans Sinhala",
        lang: "si",
        windows: &["Nirmala.ttc", "Nirmala.ttf", "iskpota.ttf"],
        macos: &["Supplemental/Sinhala Sangam MN.ttc"],
    },
    Script {
        sample: 'ก',
        ranges: &[(0x0E00, 0x0E7F)],
        family: "Noto Sans Thai",
        lang: "th",
        windows: &["LeelawUI.ttf", "leelawad.ttf", "tahoma.ttf"],
        macos: &["ThonburiUI.ttc", "Thonburi.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'ກ',
        ranges: &[(0x0E80, 0x0EFF)],
        family: "Noto Sans Lao",
        lang: "lo",
        windows: &["LeelawUI.ttf", "LaoUI.ttf"],
        macos: &["Supplemental/Lao Sangam MN.ttf", ARIAL_UNICODE],
    },
    Script {
        sample: 'ཀ',
        ranges: &[(0x0F00, 0x0FFF)],
        family: "Noto Serif Tibetan",
        lang: "bo",
        windows: &["himalaya.ttf"],
        macos: &["Supplemental/Kailasa.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'က',
        ranges: &[(0x1000, 0x109F), (0xA9E0, 0xA9FF), (0xAA60, 0xAA7F)],
        family: "Noto Sans Myanmar",
        lang: "my",
        windows: &["mmrtext.ttf"],
        macos: &["NotoSansMyanmar.ttc", "Supplemental/Myanmar Sangam MN.ttc"],
    },
    Script {
        sample: 'ក',
        ranges: &[(0x1780, 0x17FF), (0x19E0, 0x19FF)],
        family: "Noto Sans Khmer",
        lang: "km",
        windows: &["LeelawUI.ttf", "KhmerUI.ttf"],
        macos: &["Supplemental/Khmer Sangam MN.ttf"],
    },
    Script {
        sample: 'ა',
        ranges: &[(0x10A0, 0x10FF), (0x1C90, 0x1CBF), (0x2D00, 0x2D2F)],
        family: "Noto Sans Georgian",
        lang: "ka",
        windows: &["segoeui.ttf", "sylfaen.ttf"],
        macos: &["SFGeorgian.ttf", "Helvetica.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'Ա',
        ranges: &[(0x0530, 0x058F), (0xFB13, 0xFB17)],
        family: "Noto Sans Armenian",
        lang: "hy",
        windows: &["segoeui.ttf", "sylfaen.ttf"],
        macos: &["SFArmenian.ttf", "NotoSansArmenian.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'አ',
        ranges: &[(0x1200, 0x139F), (0x2D80, 0x2DDF), (0xAB00, 0xAB2F)],
        family: "Noto Sans Ethiopic",
        lang: "am",
        windows: &["ebrima.ttf", "nyala.ttf"],
        macos: &["Supplemental/Kefa.ttc", "Kefa.ttc"],
    },
    Script {
        sample: 'א',
        ranges: &[(0x0590, 0x05FF), (0xFB1D, 0xFB4F)],
        family: "Noto Sans Hebrew",
        lang: "he",
        windows: &["segoeui.ttf", "arial.ttf"],
        macos: &["SFHebrew.ttf", "ArialHB.ttc", ARIAL_UNICODE],
    },
    Script {
        sample: 'ا',
        ranges: &[
            (0x0600, 0x06FF),
            (0x0750, 0x077F),
            (0x0870, 0x08FF),
            (0xFB50, 0xFDFF),
            (0xFE70, 0xFEFE),
        ],
        family: "Noto Sans Arabic",
        lang: "ar",
        windows: &["segoeui.ttf", "arial.ttf"],
        macos: &["SFArabic.ttf", "GeezaPro.ttc", ARIAL_UNICODE],
    },
];

/// The first code point of any script above: text below it is Inter's.
const FIRST: char = '\u{0530}';

/// Which of [`SCRIPTS`] a character is written in.
fn script_of(c: char) -> Option<usize> {
    if c < FIRST {
        return None;
    }
    let c = c as u32;
    SCRIPTS
        .iter()
        .position(|s| s.ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&c)))
}

/// One face in a mapped font file.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Face {
    pub bytes: &'static [u8],
    pub index: u32,
}

impl Face {
    pub(crate) fn font(self) -> Option<skrifa::FontRef<'static>> {
        skrifa::FontRef::from_index(self.bytes, self.index).ok()
    }

    /// Whether the face can draw `c`. An outline is asked for as well as a mapping: epaint
    /// draws nothing else, so a bitmap font would only swap the box for a blank.
    fn draws(self, c: char) -> bool {
        self.font().is_some_and(|font| {
            font.charmap()
                .map(c)
                .is_some_and(|glyph| font.outline_glyphs().get(glyph).is_some())
        })
    }
}

/// The system's face for the script `c` is written in, looked up once per script. Blocks on the
/// lookup, so not for the UI thread.
pub(crate) fn face_for(c: char) -> Option<Face> {
    static FOUND: Mutex<Option<HashMap<usize, Option<Face>>>> = Mutex::new(None);

    let script = script_of(c)?;
    let mut found = FOUND.lock().ok()?;
    let found = found.get_or_insert_default();
    if let Some(face) = found.get(&script) {
        return *face;
    }
    let wanted = &SCRIPTS[script];
    // One file often covers several scripts, and mapping it again would register it twice.
    let face = found
        .values()
        .flatten()
        .copied()
        .find(|face| face.draws(wanted.sample))
        .or_else(|| look_up(wanted));
    if face.is_none() {
        tracing::info!(lang = wanted.lang, "no system font for this script");
    }
    found.insert(script, face);
    face
}

fn look_up(script: &Script) -> Option<Face> {
    candidates(script).find_map(|(path, index)| {
        let face = Face {
            bytes: theme::mapped_font(&path)?,
            index,
        };
        // fontconfig always answers with something, and a fixed path may hold an older cut of
        // the font: only one that has the script will do.
        face.draws(script.sample).then(|| {
            tracing::debug!(path = %path.display(), index, lang = script.lang, "script font");
            face
        })
    })
}

#[cfg(target_os = "windows")]
fn candidates(script: &Script) -> impl Iterator<Item = (PathBuf, u32)> {
    let fonts = std::env::var_os("WINDIR")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join("Fonts");
    script.windows.iter().map(move |file| (fonts.join(file), 0))
}

#[cfg(target_os = "macos")]
fn candidates(script: &Script) -> impl Iterator<Item = (PathBuf, u32)> {
    let fonts = Path::new("/System/Library/Fonts");
    script.macos.iter().map(move |file| (fonts.join(file), 0))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn candidates(script: &Script) -> impl Iterator<Item = (PathBuf, u32)> {
    [
        format!("{},sans-serif:lang={}", script.family, script.lang),
        // The language's own orthography can rule out a font that has the letters all the same.
        format!("sans-serif:charset={:x}", script.sample as u32),
    ]
    .into_iter()
    .filter_map(|pattern| {
        let out = std::process::Command::new("fc-match")
            .args(["-f", "%{file}\n%{index}", &pattern])
            .output()
            .inspect_err(|e| tracing::warn!(error = %e, "could not ask fontconfig for a font"))
            .ok()?;
        parse_match(&String::from_utf8_lossy(&out.stdout))
    })
}

/// fontconfig's answer: the file, then the face in it. The upper half of that number names an
/// instance of a variable font, which is chosen by weight here instead.
#[cfg_attr(any(target_os = "windows", target_os = "macos"), allow(dead_code))]
fn parse_match(answer: &str) -> Option<(PathBuf, u32)> {
    let (file, index) = answer.trim_end().rsplit_once('\n')?;
    let index: u32 = index.trim().parse().ok()?;
    (!file.is_empty()).then(|| (Path::new(file).to_path_buf(), index & 0xFFFF))
}

/// Watches what is drawn for scripts without a font, and adds the font.
#[derive(Default)]
pub struct ScriptFonts {
    /// The scripts already seen, by position in [`SCRIPTS`]: each is dealt with once.
    seen: u32,
}

const _: () = assert!(SCRIPTS.len() < 32, "one bit each in `ScriptFonts::seen`");

impl ScriptFonts {
    /// The first character of every script in `shape` not seen before.
    fn new_scripts(&mut self, shape: &Shape, new: &mut Vec<char>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| self.new_scripts(s, new)),
            Shape::Text(text) if !text.galley.job.text.is_ascii() => {
                for c in text.galley.job.text.chars() {
                    if let Some(script) = script_of(c)
                        && self.seen & (1 << script) == 0
                    {
                        self.seen |= 1 << script;
                        new.push(c);
                    }
                }
            }
            _ => {}
        }
    }
}

impl egui::Plugin for ScriptFonts {
    fn debug_name(&self) -> &'static str {
        "script fonts"
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let mut new = Vec::new();
        for clipped in &output.shapes {
            self.new_scripts(&clipped.shape, &mut new);
        }
        if new.is_empty() {
            return;
        }
        // Zero is how a face that lacks the character measures it.
        let font = theme::regular(13.0);
        ctx.fonts_mut(|f| new.retain(|c| f.glyph_width(&font, *c) == 0.0));
        if new.is_empty() {
            return;
        }
        // fontconfig may stop to rebuild its cache, which must not hold up the window.
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut added: Vec<Face> = Vec::new();
            for face in new.into_iter().filter_map(face_for) {
                if !added.contains(&face) {
                    ctx.add_font(font_insert(face));
                    added.push(face);
                }
            }
            if !added.is_empty() {
                ctx.request_repaint();
            }
        });
    }
}

/// The face as the last resort of every family the app draws with.
fn font_insert(face: Face) -> FontInsert {
    let mut data = FontData {
        font: Cow::Borrowed(face.bytes),
        index: face.index,
        tweak: Default::default(),
    };
    // A variable font opens at its thinnest otherwise: Fedora's Noto Sans CJK is one.
    data.tweak.coords = VariationCoords::new([(b"wght", 400.0)]);
    FontInsert::new(
        // Its address, as the bytes are mapped once and never let go.
        &format!("script-{:p}-{}", face.bytes, face.index),
        data,
        theme::text_families()
            .into_iter()
            .map(|family| InsertFontFamily {
                family,
                priority: FontPriority::Lowest,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sample_is_in_its_own_script() {
        for (i, script) in SCRIPTS.iter().enumerate() {
            assert_eq!(script_of(script.sample), Some(i), "{}", script.sample);
            assert!(script.ranges.iter().all(|&(lo, _)| lo >= FIRST as u32));
        }
    }

    #[test]
    fn what_inter_draws_is_left_alone() {
        for c in "Beyoncé Χάουζ Кино Đen Vâu … “” 🗿".chars() {
            assert_eq!(script_of(c), None, "{c}");
        }
    }

    #[test]
    fn a_match_is_read_with_its_face() {
        assert_eq!(
            parse_match("/run/host/fonts/noto-cjk/NotoSansCJK-Regular.ttc\n1"),
            Some((
                PathBuf::from("/run/host/fonts/noto-cjk/NotoSansCJK-Regular.ttc"),
                1
            ))
        );
        // The fourth instance of face 2 in a variable collection.
        assert_eq!(
            parse_match("/f/NotoSansCJK-VF.ttc\n262146"),
            Some((PathBuf::from("/f/NotoSansCJK-VF.ttc"), 2))
        );
        assert_eq!(parse_match(""), None);
        assert_eq!(parse_match("\n0"), None);
    }

    /// Text in a script nothing registered covers gets its font, without anyone asking for it.
    /// Scripts this machine has no font for are passed over: a build server may have none.
    #[test]
    fn a_script_on_screen_gets_its_font() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        ctx.add_plugin(ScriptFonts::default());
        let text: String = SCRIPTS.iter().map(|s| s.sample).collect();
        let frame = || {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.label(&text);
            });
            out.textures_delta.clear();
        };
        let font = theme::regular(13.0);
        let missing = || -> Vec<char> {
            SCRIPTS
                .iter()
                .map(|s| s.sample)
                .filter(|c| ctx.fonts_mut(|f| f.glyph_width(&font, *c)) == 0.0)
                .collect()
        };
        frame();
        // The same lookup the plugin's thread makes, so this waits for what it needs.
        let expected: Vec<char> = missing()
            .into_iter()
            .filter(|c| face_for(*c).is_none())
            .collect();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while missing() != expected && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
            frame();
        }
        assert_eq!(missing(), expected);
    }
}
