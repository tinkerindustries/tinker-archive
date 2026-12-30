//! Which of the system's fonts draws what the app's own font lacks (docs/design/gui.md, section 7).
//!
//! Slint asks the fonts in this order: the app's, the system's interface and sans serif ones, one that the system
//! gives for the script, and the ones for Han. It knows no language, and it leaves a blank where none of them has the
//! character. The last list is asked for text of every script, so this module keeps it: the font for the language that
//! the text is probably in comes first, and any other font that a character turned out to need comes last.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::prelude::{LocationRef, Size};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use slint::fontique_012::fontique::{
    Collection, FallbackKey, FamilyId, GenericFamily, Language, Script, SourceCache,
};
use slint::fontique_012::shared_collection;
use unicode_script::UnicodeScript;

const HAN: Script = Script::from_bytes(*b"Hani");
/// Most emoji are from here on. Slint asks the emoji font only for those that are in colour unless told otherwise.
const EMOJI: char = '\u{1f000}';
/// Fonts whose only purpose is to have a shape, or none, for every character.
const PLACEHOLDERS: [&str; 3] = ["LastResort", "Adobe Blank", "Tofu"];

/// The planes that have characters with a shape. Above them are only tags, selectors and private ones.
const PLANES: usize = 0x4_0000;
const UNKNOWN: u8 = 0;
const DRAWN: u8 = 1;
const MISSING: u8 = 2;
/// What is known of each character. Every letter of every name in an archive is looked up here.
static KNOWN: [AtomicU8; PLANES] = [const { AtomicU8::new(UNKNOWN) }; PLANES];
/// Empty until [`start`], and then every character counts as drawn.
static FONTS: OnceLock<Mutex<Fonts>> = OnceLock::new();

struct Fonts {
    collection: Collection,
    sources: SourceCache,
    /// The user's languages that are written with Han characters, the preferred one first.
    user: Vec<&'static str>,
    /// What the system gives for Han characters when no language is named.
    ordinary: Option<FamilyId>,
    /// Those that a character needed.
    extra: Vec<FamilyId>,
    installed: Option<Installed>,
}

/// Every installed family, and the first that has each character: its place in the list and one more.
struct Installed {
    families: Vec<FamilyId>,
    first: Vec<u16>,
}

/// Call on the UI thread, after the backend has been chosen and before the first window.
pub fn start() {
    let mut collection = shared_collection();
    let ordinary = collection
        .fallback_families(FallbackKey::new(HAN, None))
        .next();
    let mut fonts = Fonts {
        collection,
        sources: SourceCache::default(),
        user: han_languages(sys_locale::get_locales()),
        ordinary,
        extra: Vec::new(),
        installed: None,
    };
    fonts.prefer(None);
    let _ = FONTS.set(Mutex::new(fonts));
}

/// Whether a font has a shape for `c`. The first time that a character is asked for may take some milliseconds.
pub fn draws(c: char) -> bool {
    let Some(known) = KNOWN.get(c as usize) else {
        return true;
    };
    match known.load(Ordering::Relaxed) {
        DRAWN => return true,
        MISSING => return false,
        _ => {}
    }
    let Some(fonts) = FONTS.get() else {
        return true;
    };
    let drawn = fonts
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .draws(c);
    known.store(if drawn { DRAWN } else { MISSING }, Ordering::Relaxed);
    drawn
}

/// Draws Han characters and their punctuation from now on as in `language`, or as the user's languages have them.
pub fn read_as(language: Option<&'static str>) {
    if let Some(fonts) = FONTS.get() {
        fonts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .prefer(language);
    }
}

/// The language that a name shows itself to be in, of those that write the same characters differently. Chinese does
/// not show: the others use its characters too. `の` alone says nothing, as names in Chinese use it for style.
pub fn language_of(name: &str) -> Option<&'static str> {
    use unicode_script::Script::{Hangul, Hiragana, Katakana};
    if name.is_ascii() {
        return None;
    }
    name.chars().find_map(|c| match c.script() {
        Hiragana | Katakana if c != 'の' => Some("ja"),
        Hangul => Some("ko"),
        _ => None,
    })
}

/// Those of `locales` that are written with Han characters, as the font library names them.
fn han_languages(locales: impl Iterator<Item = String>) -> Vec<&'static str> {
    let mut languages = Vec::new();
    for locale in locales {
        let mut parts = locale.split(['-', '_']);
        let language = match parts.next() {
            Some("ja") => "ja",
            Some("ko") => "ko",
            Some("zh" | "yue") => {
                let rest: Vec<_> = parts.collect();
                let has = |part: &str| rest.iter().any(|p| p.eq_ignore_ascii_case(part));
                if has("HK") || has("MO") {
                    "zh-HK"
                } else if has("TW") || has("Hant") {
                    "zh-TW"
                } else {
                    "zh-CN"
                }
            }
            _ => continue,
        };
        if !languages.contains(&language) {
            languages.push(language);
        }
    }
    languages
}

impl Fonts {
    fn prefer(&mut self, language: Option<&'static str>) {
        let mut families: Vec<_> = language
            .into_iter()
            .chain(self.user.clone())
            .filter_map(|language| self.for_language(language))
            .collect();
        families.extend(self.ordinary);
        families.extend(&self.extra);
        let mut seen = HashSet::new();
        families.retain(|family| seen.insert(*family));
        self.collection
            .set_fallbacks(FallbackKey::new(HAN, None), families.into_iter());
    }

    fn for_language(&mut self, language: &str) -> Option<FamilyId> {
        // The system's own choice for these is a font that the font library cannot read, and it gives the one for
        // simplified Chinese in its place.
        if cfg!(target_os = "macos")
            && matches!(language, "zh-TW" | "zh-HK")
            && let Some(family) = self.collection.family_id("Heiti TC")
        {
            return Some(family);
        }
        let key = FallbackKey::new(HAN, Some(&Language::parse(language).ok()?));
        // The font library takes simplified Chinese to be the same as no language, and that list is ours.
        if key.is_default() {
            return self.ordinary;
        }
        self.collection.fallback_families(key).next()
    }

    fn draws(&mut self, c: char) -> bool {
        let script = c.script().short_name().as_bytes().try_into();
        let script = script.map_or(HAN, Script::from_bytes);
        let mut chosen = self.generic(GenericFamily::SystemUi);
        chosen.extend(self.generic(GenericFamily::SansSerif));
        for script in [script, HAN] {
            chosen.extend(
                self.collection
                    .fallback_families(FallbackKey::new(script, None)),
            );
        }
        // Slint takes the first that has the character, whether or not there is anything to see.
        for family in chosen {
            if let Some(visible) = self.shape(family, c) {
                return visible;
            }
        }
        let emoji = (c >= EMOJI)
            .then(|| self.generic(GenericFamily::Emoji))
            .into_iter()
            .flatten()
            .find(|family| self.shape(*family, c) == Some(true));
        let Some(family) = emoji.or_else(|| self.installed(c)) else {
            return false;
        };
        if self.shape(family, c) != Some(true) {
            return false;
        }
        self.extra.push(family);
        self.collection
            .append_fallbacks(FallbackKey::new(HAN, None), std::iter::once(family))
    }

    fn generic(&mut self, generic: GenericFamily) -> Vec<FamilyId> {
        self.collection.generic_families(generic).collect()
    }

    /// Whether the character can be seen in this font, or nothing if the font does not have it.
    fn shape(&mut self, family: FamilyId, c: char) -> Option<bool> {
        let family = self.collection.family(family)?;
        let info = family.default_font()?;
        let data = info.load(Some(&mut self.sources))?;
        let glyph = info.charmap_index().charmap(data.as_ref())?.map(c)?;
        if glyph == 0 {
            return None;
        }
        let font = FontRef::from_index(data.as_ref(), info.index()).ok()?;
        Some(visible(&font, GlyphId::new(glyph)))
    }

    fn installed(&mut self, c: char) -> Option<FamilyId> {
        if self.installed.is_none() {
            self.installed = Some(self.look_through());
            // Every font there is has been read into it.
            self.sources = SourceCache::default();
        }
        let installed = self.installed.as_ref()?;
        let place = usize::from(*installed.first.get(c as usize)?);
        installed.families.get(place.checked_sub(1)?).copied()
    }

    /// Reads which characters every installed font has. Only a name that needs another font causes it.
    fn look_through(&mut self) -> Installed {
        let mut names: Vec<_> = self
            .collection
            .family_names()
            .filter(|name| !PLACEHOLDERS.iter().any(|p| name.contains(p)))
            .map(str::to_owned)
            .collect();
        // Fonts made for symbols come first. Emoji, and those that the system hides, come last.
        names.sort_by_cached_key(|name| {
            let last = name.starts_with('.') || name.contains("Emoji");
            (last, !name.contains("Symbol"), name.clone())
        });
        let mut families = Vec::new();
        let mut first = vec![0u16; PLANES];
        for name in names {
            let Some(family) = self.collection.family_by_name(&name) else {
                continue;
            };
            let Some(info) = family.default_font() else {
                continue;
            };
            let Some(data) = info.load(Some(&mut self.sources)) else {
                continue;
            };
            let Ok(font) = FontRef::from_index(data.as_ref(), info.index()) else {
                continue;
            };
            families.push(family.id());
            let Ok(place) = u16::try_from(families.len()) else {
                break;
            };
            for (character, glyph) in font.charmap().mappings() {
                if glyph.to_u32() != 0
                    && let Some(first @ 0) = first.get_mut(character as usize)
                {
                    *first = place;
                }
            }
        }
        Installed { families, first }
    }
}

/// Whether anything is drawn for a glyph. Some fonts have an empty one for a character that they do not draw.
fn visible(font: &FontRef, glyph: GlyphId) -> bool {
    struct Pen(bool);
    impl OutlinePen for Pen {
        fn move_to(&mut self, _: f32, _: f32) {}
        fn line_to(&mut self, _: f32, _: f32) {
            self.0 = true;
        }
        fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {
            self.0 = true;
        }
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
            self.0 = true;
        }
        fn close(&mut self) {}
    }
    let mut pen = Pen(false);
    let outline = font.outline_glyphs().get(glyph).is_some_and(|outline| {
        let settings = DrawSettings::unhinted(Size::new(16.0), LocationRef::default());
        outline.draw(settings, &mut pen).is_ok()
    });
    (outline && pen.0)
        || font.color_glyphs().get(glyph).is_some()
        || font
            .bitmap_strikes()
            .glyph_for_size(Size::new(16.0), glyph)
            .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_tells_its_language_only_by_letters_that_no_other_has() {
        for (name, language) in [
            ("東京、大阪の写真.zip", None),
            ("東京、大阪のメモ.zip", Some("ja")),
            ("ひらがな", Some("ja")),
            ("한국어 漢字.txt", Some("ko")),
            ("旅行、照片.txt", None),
            ("notes.txt", None),
            ("café", None),
        ] {
            assert_eq!(language_of(name), language, "{name}");
        }
    }

    #[test]
    fn the_users_languages_keep_their_order() {
        let read = |locales: &[&str]| han_languages(locales.iter().map(|l| (*l).to_owned()));
        assert_eq!(read(&["en-AU", "ja-JP", "zh-Hans-CN"]), ["ja", "zh-CN"]);
        assert_eq!(
            read(&["zh-Hant-HK", "zh_TW", "zh-Hant"]),
            ["zh-HK", "zh-TW"]
        );
        assert_eq!(read(&["ko", "ko-KR", "", "C"]), ["ko"]);
        assert!(read(&["en-AU", "de"]).is_empty());
    }
}
