//! Turning names, sizes and paths into what the window shows.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::OnceLock;

use tinker_archive_core::display_name;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::{is_combining_mark, is_public_assigned};

use crate::fonts;
use crate::platform::Numbers;

static NUMBERS: OnceLock<Numbers> = OnceLock::new();

/// Sets the system's separators, once, when the app starts. Without it numbers are written the English way.
pub fn set_numbers(numbers: Numbers) {
    let _ = NUMBERS.set(numbers);
}

fn numbers() -> &'static Numbers {
    NUMBERS.get_or_init(Numbers::default)
}

/// A whole number with the system's separator between thousands.
pub fn number(value: u64) -> String {
    let digits = value.to_string();
    let group = &numbers().group;
    let mut shown = String::with_capacity(digits.len() + digits.len() / 3 * group.len());
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            shown.push_str(group);
        }
        shown.push(digit);
    }
    shown
}

/// `1 file`, `2 files`.
pub fn count(value: u64, thing: &str) -> String {
    let plural = if value == 1 { "" } else { "s" };
    format!("{} {thing}{plural}", number(value))
}

/// Powers of 1000: one decimal under 100, none from 100, none for KB.
pub fn size(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut units = ["KB", "MB", "GB", "TB"].into_iter();
    let mut unit = units.next().unwrap_or_default();
    // What would round to 1000 belongs to the next unit.
    while value >= 999.5 {
        let Some(next) = units.next() else { break };
        value /= 1000.0;
        unit = next;
    }
    if unit == "KB" || value >= 99.95 {
        format!("{} {unit}", number(value.round() as u64))
    } else {
        let tenths = (value * 10.0).round() as u64;
        format!(
            "{}{}{} {unit}",
            number(tenths / 10),
            numbers().decimal,
            tenths % 10
        )
    }
}

/// How what is shown of a name differs from the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changed {
    /// Something in it cannot be seen, or would have disguised the rest. It shows as the replacement mark.
    Hidden,
    /// Letters or digits that fonts may lack are shown as the ordinary ones they stand for, or a character that no
    /// font has shows as the replacement mark.
    Lettering,
}

/// A name from an archive or a path as it is safe to show, and how it differs from the name, if it does. Of the two
/// ways, [`Changed::Hidden`] is the one told when a name has both.
pub fn clean(text: &str) -> (String, Option<Changed>) {
    let shown = display_name(text);
    let mut changed = matches!(shown, Cow::Owned(_)).then_some(Changed::Hidden);
    if shown.is_ascii()
        || !shown
            .chars()
            .any(|c| !c.is_ascii() && stand_in(c).is_some())
    {
        return (shown.into_owned(), changed);
    }
    let mut legible = String::with_capacity(shown.len());
    for c in shown.chars() {
        match stand_in(c) {
            Some((other, how)) => {
                legible.push_str(&other);
                if changed != Some(Changed::Hidden) {
                    changed = Some(how);
                }
            }
            None => legible.push(c),
        }
    }
    (legible, changed)
}

/// What to show for a character that fonts may lack: the software renderer draws such a one as a blank, so that a name
/// can look like only its extension. Mathematical and enclosed letters and digits are shown as the ordinary
/// ones they stand for. A character that is private, or that Unicode has not assigned, has no shape to draw.
fn stand_in(c: char) -> Option<(String, Changed)> {
    if !is_public_assigned(c) {
        return Some(('\u{fffd}'.into(), Changed::Hidden));
    }
    // `Ⓜ` is left out: it is also an emoji.
    let lettering = matches!(
        c,
        '\u{1d400}'..='\u{1d7ff}' | '\u{2460}'..='\u{24ff}' | '\u{1f100}'..='\u{1f1ff}'
    ) && c != '\u{24c2}';
    if !lettering {
        let blank = shaped(c) && !fonts::draws(c);
        return blank.then(|| ('\u{fffd}'.into(), Changed::Lettering));
    }
    // Those with no ordinary form stay, the emoji among them.
    let plain: String = std::iter::once(c).nfkc().collect();
    (!plain.chars().eq([c])).then_some((plain, Changed::Lettering))
}

/// Whether there should be something to see for a character by itself. Marks go with the letter before them.
fn shaped(c: char) -> bool {
    !(c.is_whitespace()
        || is_combining_mark(c)
        || matches!(
            c,
            '\u{ad}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{200b}'..='\u{200d}' | '\u{2060}'..='\u{2064}'
                | '\u{206a}'..='\u{206f}' | '\u{3164}' | '\u{ffa0}' | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
        ))
}

/// [`clean`] for a name the system holds.
pub fn clean_os(text: &OsStr) -> String {
    clean(&text.to_string_lossy()).0
}

/// Splits off the extension, which is never cut: the last one, or a known pair. One of more than 12 characters is
/// part of the name.
pub fn split_name(name: &str) -> (&str, &str) {
    let Some(dot) = name.rfind('.').filter(|&d| d > 0) else {
        return (name, "");
    };
    let mut start = dot;
    let stem = &name[..dot];
    if let Some(inner) = stem.rfind('.').filter(|&d| d > 0) {
        let pair = &name[inner..];
        if [".tar.gz", ".min.js"]
            .iter()
            .any(|p| pair.eq_ignore_ascii_case(p))
        {
            start = inner;
        }
    }
    if name[start..].chars().count() > 12 {
        return (name, "");
    }
    name.split_at(start)
}

/// Lower case and without accents, for searching and sorting.
pub fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    text.nfd()
        .filter(|&c| !is_combining_mark(c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// The way people count: `2` before `10`. For folded names.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                // The digit run, without its leading zeros.
                fn take<'a>(s: &mut &'a [u8]) -> &'a [u8] {
                    let n = s.iter().take_while(|c| c.is_ascii_digit()).count();
                    let (digits, rest) = s.split_at(n);
                    *s = rest;
                    let zeros = digits.iter().take_while(|&&c| c == b'0').count();
                    &digits[zeros..]
                }
                let (m, n) = (take(&mut a), take(&mut b));
                let order = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if order.is_ne() {
                    return order;
                }
            }
            (Some(x), Some(y)) if x == y => (a, b) = (&a[1..], &b[1..]),
            (x, y) => return x.cmp(&y),
        }
    }
}

/// The folders that paths are shown from.
#[derive(Clone, Debug, Default)]
pub struct Places {
    /// Desktop, Documents and Downloads, with the system's names for them.
    pub known: Vec<(PathBuf, String)>,
    pub home: Option<PathBuf>,
}

/// A destination as the mat shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathText {
    /// The folder, its parts separated by `›`.
    pub parent: String,
    /// The item in it, or empty.
    pub leaf: String,
    /// The whole path, for the tooltip and the screen reader.
    pub full: String,
}

const SEPARATOR: &str = "  ›  ";
/// The length of the folder's part beyond which its front is cut.
const LONG: usize = 44;

/// `folder` as its parts, with `item` in it.
pub fn path_text(folder: &Path, item: Option<&OsStr>, places: &Places) -> PathText {
    let full = match item {
        Some(item) => folder.join(item),
        None => folder.to_owned(),
    };
    let parts = parts(folder, places);
    let mut first = 0;
    let shown = |first: usize| {
        let joined = parts[first..].join(SEPARATOR);
        if first > 0 {
            format!("…{SEPARATOR}{joined}")
        } else {
            joined
        }
    };
    // The last two folders are always kept.
    while parts.len() - first > 2 && shown(first).chars().count() > LONG {
        first += 1;
    }
    PathText {
        parent: shown(first),
        leaf: item.map(clean_os).unwrap_or_default(),
        full: clean_os(full.as_os_str()),
    }
}

/// One folder alone, as in `12 files are already in {folder}`: its name, or the system's for a known one.
pub fn folder_text(folder: &Path, places: &Places) -> String {
    places
        .known
        .iter()
        .find(|(path, _)| path == folder)
        .map(|(_, name)| name.clone())
        .or_else(|| folder.file_name().map(clean_os))
        .unwrap_or_else(|| clean_os(folder.as_os_str()))
}

fn parts(folder: &Path, places: &Places) -> Vec<String> {
    let below = |base: &Path, first: String| {
        let rest = folder.strip_prefix(base).ok()?;
        let mut parts = vec![first];
        parts.extend(rest.components().map(|c| clean_os(c.as_os_str())));
        Some(parts)
    };
    for (path, name) in &places.known {
        if let Some(parts) = below(path, name.clone()) {
            return parts;
        }
    }
    if let Some(home) = &places.home
        && let Some(name) = home.file_name()
        && let Some(parts) = below(home, clean_os(name))
    {
        return parts;
    }
    let mut parts = Vec::new();
    for component in folder.components() {
        match component {
            Component::Prefix(prefix) => parts.push(match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                    format!("{}:", char::from(letter.to_ascii_uppercase()))
                }
                _ => clean_os(prefix.as_os_str()),
            }),
            Component::RootDir => {}
            other => parts.push(clean_os(other.as_os_str())),
        }
    }
    if parts.is_empty() {
        parts.push(clean_os(folder.as_os_str()));
    }
    parts
}

/// The number in the name of a missing volume.
pub fn part_number(volume: &str) -> Option<u32> {
    let name = volume.to_ascii_lowercase();
    let digits_at_end = |text: &str| {
        let count = text.bytes().rev().take_while(u8::is_ascii_digit).count();
        let (rest, digits) = text.split_at(text.len() - count);
        Some((rest.to_owned(), digits.parse::<u32>().ok()?))
    };
    if let Some(stem) = name.strip_suffix(".rar") {
        let (rest, part) = digits_at_end(stem)?;
        return rest.ends_with(".part").then_some(part);
    }
    let (rest, part) = digits_at_end(&name)?;
    if rest.ends_with(".z") || rest.ends_with(".7z.") || rest.ends_with(".zip.") {
        return Some(part);
    }
    // .r00 is the second part, after the .rar file.
    rest.ends_with(".r").then(|| part.saturating_add(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_follow_the_design() {
        for (bytes, shown) in [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1 KB"),
            (2_400, "2 KB"),
            (999_499, "999 KB"),
            (999_500, "1.0 MB"),
            (14_200_000, "14.2 MB"),
            (99_960_000, "100 MB"),
            (412_000_000, "412 MB"),
            (3_200_000_000, "3.2 GB"),
            (5_000_000_000_000_000, "5,000 TB"),
        ] {
            assert_eq!(size(bytes), shown, "{bytes}");
        }
    }

    #[test]
    fn extensions_split_as_the_design_says() {
        for (name, stem, ext) in [
            ("photo.jpg", "photo", ".jpg"),
            ("backup.tar.gz", "backup", ".tar.gz"),
            ("app.min.js", "app", ".min.js"),
            ("v1.2.zip", "v1.2", ".zip"),
            ("LICENSE", "LICENSE", ""),
            (".gitignore", ".gitignore", ""),
            ("a.thisisfartoolong", "a.thisisfartoolong", ""),
        ] {
            assert_eq!(split_name(name), (stem, ext), "{name}");
        }
    }

    #[test]
    fn names_sort_as_people_count_and_search_without_accents() {
        assert_eq!(natural("day 2", "day 10"), Ordering::Less);
        assert_eq!(natural("a007", "a7"), Ordering::Equal);
        assert_eq!(fold("Þingvellir ÜBER Café"), "þingvellir uber cafe");
    }

    #[test]
    fn letters_that_fonts_may_lack_are_shown_as_ordinary_ones() {
        use Changed::{Hidden, Lettering};
        for (name, shown, how) in [
            ("\u{1d49c}\u{1d4b7}\u{1d4b8}.txt", "Abc.txt", Lettering),
            ("\u{1d7d9}\u{1d7da}.txt", "12.txt", Lettering),
            ("\u{24bd}\u{24d0}\u{2461}.txt", "Ha2.txt", Lettering),
            ("\u{2474}\u{1f130}.txt", "(1)A.txt", Lettering),
            // Something hidden is the more to be told, wherever it stands.
            ("\u{202e}\u{1d49c}", "\u{fffd}A", Hidden),
            ("\u{1d49c}\u{e000}\u{1d49c}", "A\u{fffd}A", Hidden),
            // Private, a hole among the mathematical letters, unassigned, and no character at all.
            ("\u{e000}\u{f0000}.txt", "\u{fffd}\u{fffd}.txt", Hidden),
            (
                "\u{1d455}\u{378}\u{fdd0}\u{ffff}",
                "\u{fffd}\u{fffd}\u{fffd}\u{fffd}",
                Hidden,
            ),
        ] {
            assert_eq!(clean(name), (shown.to_owned(), Some(how)), "{name:?}");
        }
    }

    #[test]
    fn ordinary_scripts_and_emoji_are_shown_as_they_are() {
        for name in [
            "caf\u{e9} \u{1e0b}.txt",
            "\u{3a9}\u{448}\u{5d3}\u{627}\u{939}\u{93f}\u{e44}\u{e17}\u{10e5}\u{531}",
            "\u{65c5}\u{884c}\u{3001}\u{30cb}\u{d55c}\u{20000}",
            // Compatibility characters that fonts do have.
            "\u{ff21}\u{ff11} \u{bd} x\u{b2} \u{2122} \u{fb01} \u{216b} \u{3251}",
            // Waving hand with a skin tone, flags, a family, a keycap, and emoji that are enclosed letters.
            "\u{1f44b}\u{1f3fd}\u{1f1f3}\u{1f1ff}\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
            "1\u{fe0f}\u{20e3} \u{1f170}\u{1f18e}\u{1f197} \u{24c2}\u{fe0f} \u{1fae9}",
            "\u{1f3f4}\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}",
        ] {
            assert_eq!(clean(name), (name.to_owned(), None), "{name:?}");
        }
    }

    #[test]
    fn hidden_characters_are_shown_as_such() {
        let (shown, changed) = clean("invoice\u{202e}fdp.exe");
        assert_eq!(changed, Some(Changed::Hidden));
        assert_eq!(shown, "invoice\u{fffd}fdp.exe");
        assert_eq!(clean("café.txt").1, None);
    }

    #[test]
    fn paths_start_at_a_known_folder_and_keep_the_last_two() {
        let places = Places {
            known: vec![(PathBuf::from("/home/u/Downloads"), "Downloads".to_owned())],
            home: Some(PathBuf::from("/home/u")),
        };
        let text = path_text(
            Path::new("/home/u/Downloads/a"),
            Some(OsStr::new("b")),
            &places,
        );
        assert_eq!(
            (text.parent.as_str(), text.leaf.as_str()),
            ("Downloads  ›  a", "b")
        );
        let long = path_text(
            Path::new("/home/u/a very long folder name/another very long one/2026/Incoming"),
            None,
            &places,
        );
        assert_eq!(long.parent, "…  ›  2026  ›  Incoming");
        assert_eq!(
            folder_text(Path::new("/home/u/Downloads"), &places),
            "Downloads"
        );
    }

    #[test]
    fn missing_parts_are_numbered() {
        for (volume, part) in [
            ("backup.part3.rar", Some(3)),
            ("backup.r00", Some(2)),
            ("a.7z.002", Some(2)),
            ("a.z03", Some(3)),
            ("a.zip", None),
        ] {
            assert_eq!(part_number(volume), part, "{volume}");
        }
    }
}
