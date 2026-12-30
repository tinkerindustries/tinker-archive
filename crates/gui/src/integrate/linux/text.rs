//! Writing a program's path into the lines of the file managers, and reading it back.
//!
//! A shell, KDE and GLib all read a word in double quotes alike: a backslash takes `"`, `\`, `$` and `` ` `` as they
//! are. A desktop file adds a layer under that, in which `\\` is one backslash, and `%%` in a command is one percent.

/// The path as one word of a command line.
pub(super) fn shell_quoted(path: &str) -> String {
    let mut word = String::from("\"");
    for c in path.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            word.push('\\');
        }
        word.push(c);
    }
    word.push('"');
    word
}

/// The word in double quotes that `line` starts with, and what follows it.
pub(super) fn quoted_word(line: &str) -> Option<(String, &str)> {
    let mut characters = line.strip_prefix('"')?.char_indices();
    let mut word = String::new();
    while let Some((at, c)) = characters.next() {
        match c {
            // The quote at the start, and this one.
            '"' => return Some((word, &line[at + 2..])),
            '\\' => match characters.next()?.1 {
                taken @ ('"' | '\\' | '$' | '`') => word.push(taken),
                other => word.extend(['\\', other]),
            },
            other => word.push(other),
        }
    }
    None
}

/// A value of a desktop file as it is written.
pub(super) fn desktop_value(text: &str) -> String {
    text.replace('\\', "\\\\")
}

/// The path as the first word of an `Exec` line.
pub(super) fn desktop_command(path: &str) -> String {
    desktop_value(&shell_quoted(path)).replace('%', "%%")
}

/// A value of a desktop file as it is meant.
pub(super) fn desktop_text(value: &str) -> String {
    let mut text = String::new();
    let mut characters = value.chars();
    while let Some(c) = characters.next() {
        if c != '\\' {
            text.push(c);
            continue;
        }
        match characters.next() {
            Some('s') => text.push(' '),
            Some('n') => text.push('\n'),
            Some('t') => text.push('\t'),
            Some('r') => text.push('\r'),
            Some('\\') => text.push('\\'),
            Some(other) => text.extend(['\\', other]),
            None => text.push('\\'),
        }
    }
    text
}

/// The program an `Exec` line of ours names.
pub(super) fn desktop_program(exec: &str) -> Option<String> {
    let line = desktop_text(exec).replace("%%", "%");
    quoted_word(&line).map(|(program, _)| program)
}

pub(super) fn xml_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The reverse, also of what Thunar writes itself when a person edits their actions.
pub(super) fn xml_meaning(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWKWARD: &str = r#"/o p t/a "b" $c `d` 100% e\f 'g' & <h>;i/tinker-archive"#;

    #[test]
    fn a_path_is_read_back_as_it_was() {
        let word = shell_quoted(AWKWARD) + " --extract-here";
        assert_eq!(
            quoted_word(&word),
            Some((AWKWARD.to_owned(), " --extract-here"))
        );
        assert_eq!(
            desktop_program(&desktop_command(AWKWARD)).as_deref(),
            Some(AWKWARD)
        );
        assert_eq!(xml_meaning(&xml_text(AWKWARD)), AWKWARD);
        assert_eq!(desktop_text(&desktop_value(AWKWARD)), AWKWARD);
    }

    #[test]
    fn what_is_not_a_quoted_word_is_nothing() {
        for line in ["", "tinker-archive", "\"open", "\"open\\"] {
            assert_eq!(quoted_word(line), None, "{line}");
        }
    }
}
