//! Everything that turns values into text for people, and back.

use std::ffi::OsStr;
use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use jiff::tz::TimeZone;

/// Whether a character from an archive or the command line may reach a
/// terminal as it is.
fn harmless(c: char) -> bool {
    !matches!(
        c,
        '\0'..='\u{1f}'
            | '\u{7f}'..='\u{9f}'
            | '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// `text` with everything that could steer a terminal spelled out. Every name,
/// link target, path and message from outside goes through here before it is
/// printed.
pub fn safe(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            c if harmless(c) => shown.push(c),
            '\n' => shown.push_str("\\n"),
            '\r' => shown.push_str("\\r"),
            '\t' => shown.push_str("\\t"),
            c if c.is_ascii() => shown.push_str(&format!("\\x{:02x}", c as u32)),
            c => shown.push_str(&format!("\\u{{{:x}}}", c as u32)),
        }
    }
    shown
}

/// [`safe`] for a name that may not be UTF-8: other bytes show as `\xff`.
pub fn safe_bytes(bytes: &[u8]) -> String {
    let mut shown = String::new();
    for chunk in bytes.utf8_chunks() {
        shown.push_str(&safe(chunk.valid()));
        for byte in chunk.invalid() {
            shown.push_str(&format!("\\x{byte:02x}"));
        }
    }
    shown
}

/// [`safe`] for a path or an argument.
pub fn safe_os(text: &OsStr) -> String {
    safe_bytes(text.as_encoded_bytes())
}

/// A name for a command in a hint, quoted if a shell needs it. A name that
/// holds something a shell or a terminal would act on becomes `ARCHIVE`, so
/// that nobody pastes what an archive's author wrote.
pub fn hint_word(word: &OsStr) -> String {
    let Some(text) = word.to_str() else {
        return "ARCHIVE".to_owned();
    };
    if text
        .chars()
        .any(|c| !harmless(c) || matches!(c, '"' | '$' | '`' | '%' | '!'))
    {
        return "ARCHIVE".to_owned();
    }
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || "._-/\\:+=,@~".contains(c));
    if plain {
        text.to_owned()
    } else {
        format!("\"{text}\"")
    }
}

/// [`hint_word`], always in quotes, as patterns are.
pub fn hint_quoted(word: &OsStr) -> String {
    let word = hint_word(word);
    if word == "ARCHIVE" || word.starts_with('"') {
        word
    } else {
        format!("\"{word}\"")
    }
}

/// A whole number with `,` between thousands.
pub fn number(value: u64) -> String {
    let digits = value.to_string();
    let mut shown = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            shown.push(',');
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

/// `512 B`, `1.2 KB`, ... in powers of 1000.
pub fn size(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    for unit in ["KB", "MB", "GB"] {
        // What would round to 1000.0 belongs to the next unit.
        if value < 999.95 {
            return format!("{value:.1} {unit}");
        }
        value /= 1000.0;
    }
    format!("{value:.1} TB")
}

/// `1.8 s`, `2:05` or `1:02:05`.
pub fn duration(elapsed: Duration) -> String {
    let tenths = (elapsed.as_secs_f64() * 10.0).round() as u64;
    if tenths < 600 {
        return format!("{}.{} s", tenths / 10, tenths % 10);
    }
    clock(elapsed)
}

/// `0:05`, `2:05` or `1:02:05`.
pub fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// A SIZE from the command line: a number, optionally with a fraction and a
/// unit.
pub fn parse_size(text: &str) -> Option<u64> {
    let end = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(text.len());
    let (value, unit) = text.split_at(end);
    let value: f64 = value.parse().ok()?;
    let scale: u64 = match unit.to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1000,
        "m" | "mb" => 1000_u64.pow(2),
        "g" | "gb" => 1000_u64.pow(3),
        "t" | "tb" => 1000_u64.pow(4),
        "kib" => 1 << 10,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        "tib" => 1 << 40,
        _ => return None,
    };
    let bytes = value * scale as f64;
    (bytes.is_finite() && bytes < u64::MAX as f64).then_some(bytes as u64)
}

fn formatted(time: SystemTime, zone: TimeZone, format: &str) -> Option<String> {
    let time = Timestamp::try_from(time).ok()?;
    Some(time.to_zoned(zone).strftime(format).to_string())
}

/// `2026-03-01 10:12` in local time, with seconds if asked.
pub fn local_time(time: SystemTime, seconds: bool) -> Option<String> {
    let format = if seconds {
        "%Y-%m-%d %H:%M:%S"
    } else {
        "%Y-%m-%d %H:%M"
    };
    formatted(time, TimeZone::system(), format)
}

/// RFC 3339 in UTC, with a fraction if there is one.
pub fn utc_time(time: SystemTime) -> Option<String> {
    let whole = formatted(time, TimeZone::UTC, "%Y-%m-%dT%H:%M:%S")?;
    let nanoseconds = Timestamp::try_from(time)
        .ok()?
        .subsec_nanosecond()
        .unsigned_abs();
    let fraction = if nanoseconds == 0 {
        String::new()
    } else {
        format!(".{nanoseconds:09}")
            .trim_end_matches('0')
            .to_owned()
    };
    Some(format!("{whole}{fraction}Z"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row39_nothing_that_steers_a_terminal_comes_through() {
        assert_eq!(safe("a\x1b[31mb\r\n\tc\x07"), "a\\x1b[31mb\\r\\n\\tc\\x07");
        assert_eq!(safe("\u{202e}gpj.exe\u{9b}"), "\\u{202e}gpj.exe\\u{9b}");
        assert_eq!(safe("caf\u{e9} \\ \u{1f600}"), "caf\u{e9} \\ \u{1f600}");
        assert_eq!(safe_bytes(b"caf\xe9\xff\n"), "caf\\xe9\\xff\\n");
    }

    #[test]
    fn hints_quote_what_needs_it_and_hide_what_is_dangerous() {
        let word = |text| hint_word(OsStr::new(text));
        assert_eq!(word("a.tgz"), "a.tgz");
        assert_eq!(word("out/"), "out/");
        assert_eq!(word("my file.zip"), "\"my file.zip\"");
        for dangerous in ["$(x).zip", "a\"b", "%PATH%", "a`b", "a!b", "a\x1bb"] {
            assert_eq!(word(dangerous), "ARCHIVE", "{dangerous:?}");
        }
        assert_eq!(
            hint_quoted(OsStr::new("docs/readme.md")),
            "\"docs/readme.md\""
        );
    }

    #[test]
    fn numbers_sizes_and_times_read_as_the_design_says() {
        assert_eq!(number(1204), "1,204");
        assert_eq!(number(1_000_000), "1,000,000");
        assert_eq!(number(12), "12");
        assert_eq!(count(1, "file"), "1 file");
        assert_eq!(size(512), "512 B");
        assert_eq!(size(49_500), "49.5 KB");
        assert_eq!(size(999_960), "1.0 MB");
        assert_eq!(size(356_200_000), "356.2 MB");
        assert_eq!(duration(Duration::from_millis(1849)), "1.8 s");
        assert_eq!(duration(Duration::from_millis(59_990)), "0:59");
        assert_eq!(duration(Duration::from_secs(125)), "2:05");
        assert_eq!(duration(Duration::from_secs(3725)), "1:02:05");
    }

    #[test]
    fn sizes_on_the_command_line() {
        assert_eq!(parse_size("10"), Some(10));
        assert_eq!(parse_size("1KB"), Some(1000));
        assert_eq!(parse_size("1.5k"), Some(1500));
        assert_eq!(parse_size("2GiB"), Some(2 << 30));
        assert_eq!(parse_size("1tib"), Some(1 << 40));
        for wrong in ["", "KB", "1XB", "-1", "1..5", "1 KB", "none"] {
            assert_eq!(parse_size(wrong), None, "{wrong}");
        }
    }
}
