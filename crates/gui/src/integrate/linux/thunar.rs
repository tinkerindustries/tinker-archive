//! Thunar's list of actions, `uca.xml`, which belongs to the person: it is changed as text, and nothing but our own
//! blocks is touched.

use std::ops::Range;

use super::text::xml_meaning;

const END: &str = "</actions>";

/// Where the block of the action `id` is, with its whole lines.
fn block(file: &str, id: &str) -> Option<Range<usize>> {
    let mark = format!("<unique-id>tinker-archive-{id}</unique-id>");
    let at = file.find(&mark)?;
    let start = file[..at].rfind("<action>")?;
    // The id must be inside that block, not after it.
    if file[start..at].contains("</action>") {
        return None;
    }
    let close = "</action>";
    let mut end = at + file[at..].find(close)? + close.len();
    let line = file[..start].rfind('\n').map_or(0, |at| at + 1);
    let start = if file[line..start].chars().all(|c| c == ' ' || c == '\t') {
        line
    } else {
        start
    };
    let rest = &file[end..];
    if rest.starts_with("\r\n") {
        end += 2;
    } else if rest.starts_with('\n') {
        end += 1;
    }
    Some(start..end)
}

/// The command of the action `id`: `None` if there is no such action, `Some(None)` if it has no command.
pub(super) fn command(file: &str, id: &str) -> Option<Option<String>> {
    let block = &file[block(file, id)?];
    let command = block
        .split_once("<command>")
        .and_then(|(_, rest)| rest.split_once("</command>"))
        .map(|(command, _)| xml_meaning(command));
    Some(command)
}

/// The file without the action `id`.
pub(super) fn without(file: &str, id: &str) -> String {
    let mut file = file.to_owned();
    while let Some(range) = block(&file, id) {
        file.replace_range(range, "");
    }
    file
}

/// The file with the action `id`: where it is already, so that writing it again changes nothing, and otherwise at the
/// end of the list. `None` if the list has no end. `command` is as XML holds it.
pub(super) fn with(file: &str, name: &str, id: &str, command: &str) -> Option<String> {
    let end = file.rfind(END)?;
    let ours = format!(
        "<action>\n\
         \t<icon>tinker-archive</icon>\n\
         \t<name>{name}</name>\n\
         \t<unique-id>tinker-archive-{id}</unique-id>\n\
         \t<command>{command}</command>\n\
         \t<description>Extract with Tinker Archive</description>\n\
         \t<patterns>*.zip;*.7z;*.rar;*.tar;*.gz;*.tgz;*.001</patterns>\n\
         \t<other-files/>\n\
         </action>\n"
    );
    if let Some(there) = block(file, id) {
        // A second one of the same action, as a copy made by hand would be, goes.
        let rest = without(&file[there.end..], id);
        return Some(format!("{}{ours}{rest}", &file[..there.start]));
    }
    // Above the line of `</actions>`, so that taking the block out again leaves that line as it was.
    let line = file[..end].rfind('\n').map_or(0, |at| at + 1);
    let at = if file[line..end].chars().all(|c| c == ' ' || c == '\t') {
        line
    } else {
        end
    };
    let mut new = file.to_owned();
    new.insert_str(at, &ours);
    Some(new)
}
