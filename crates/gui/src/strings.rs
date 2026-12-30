//! Every sentence the app shows, in one place. docs/design/gui.md, section 13, has the list.
//!
//! Plain words and short sentences: what happened, then what to do. Names that come from an archive or a path are
//! passed in already cleaned ([`crate::text::clean`]).

use tinker_archive_core::UnsafeReason;

use crate::integrate::{FileManager, Note};
use crate::text::{count, number, size};

pub const APP: &str = "Tinker Archive";
/// What the file manager is called, in `Show in {explorer}`.
pub const EXPLORER: &str = if cfg!(windows) {
    "Explorer"
} else if cfg!(target_os = "macos") {
    "Finder"
} else {
    "folder"
};

// Buttons and links.
pub const OPEN_AN_ARCHIVE: &str = "Open an archive…";
pub const OPEN_ANOTHER: &str = "Open another…";
pub const EXTRACT_ALL: &str = "Extract all";
pub const CANCEL: &str = "Cancel";
pub const TRY_AGAIN: &str = "Try again";
pub const BACK_TO_CONTENTS: &str = "Back to contents";
pub const DELETE_THOSE_FILES: &str = "Delete those files";
pub const CHANGE: &str = "Change…";
pub const CLEAR: &str = "Clear";
pub const USE_THAT_ONE: &str = "Use that one";
pub const ENTER_PASSWORD: &str = "Enter password…";
pub const CHOOSE_ANOTHER_FOLDER: &str = "Choose another folder…";

pub fn show_in_explorer() -> String {
    format!("Show in {EXPLORER}")
}

/// The main button for a selection: the number of top-most things selected.
pub fn extract_items(items: u64, one_is_a_file: bool) -> String {
    match items {
        1 if one_is_a_file => "Extract 1 file".to_owned(),
        _ => format!("Extract {}", count(items, "item")),
    }
}

/// The main button when some entries cannot be extracted.
pub fn extract_files(files: u64) -> String {
    format!("Extract {}", count(files, "file"))
}

// The facts line.

/// `ZIP, 1,284 files, 3.2 GB unpacked`.
pub fn facts(format: &str, files: u64, unpacked: Option<u64>, locked: bool) -> String {
    let mut facts = format!("{format}, {}", count(files, "file"));
    if let Some(unpacked) = unpacked {
        facts.push_str(&format!(", {} unpacked", size(unpacked)));
    }
    if locked {
        facts.push_str(", locked");
    }
    facts
}

pub fn facts_empty(format: &str) -> String {
    format!("{format}, empty")
}

pub fn facts_locked(format: &str) -> String {
    format!("{format}, locked")
}

pub fn facts_unsafe(facts: &str, unsafe_items: u64) -> String {
    format!(
        "{facts}. {} won’t be extracted.",
        count(unsafe_items, "unsafe item")
    )
}

pub fn selected(items: u64, bytes: Option<u64>) -> String {
    let items = count(items, "item");
    match bytes {
        Some(bytes) => format!("{items} selected, {}.", size(bytes)),
        None => format!("{items} selected."),
    }
}

pub const OPENING: &str = "Opening…";

pub fn reading(files: u64) -> String {
    format!("Reading, {} so far", count(files, "file"))
}

pub fn damaged_after(files: u64) -> String {
    format!(
        "Damaged after {}. Those can still be extracted.",
        count(files, "file")
    )
}

pub fn stopped_reading(files: u64) -> String {
    format!(
        "Stopped reading after {}. This unpacks to far more than expected.",
        count(files, "file")
    )
}

/// `about 20 seconds left`.
pub fn time_left(seconds: u64) -> String {
    match seconds {
        0..=5 => "a few seconds left".to_owned(),
        6..=59 => format!("about {seconds} seconds left"),
        60..=3599 => format!("about {} left", count(seconds / 60, "minute")),
        _ => format!("about {} left", count(seconds / 3600, "hour")),
    }
}

pub fn extracting(done: u64, total: Option<u64>, left: Option<u64>) -> String {
    let mut facts = match total {
        Some(total) => format!("{} of {}", number(done), count(total, "file")),
        None => format!("{} so far", count(done, "file")),
    };
    if let Some(left) = left {
        facts.push_str(", ");
        facts.push_str(&time_left(left));
    }
    facts
}

pub const WAITING_FOR_ANSWER: &str = "Waiting for your answer";
pub const WAITING_TO_START: &str = "Waiting to start";
/// `{folder}` of `Stop extracting?` for several archives that go beside themselves.
pub const THEIR_FOLDERS: &str = "their folders";
/// The second button of a job window that has something to show.
pub const DETAILS: &str = "Details";

pub const READY_TO_DRAG: &str = "Ready. Drag again, or press Extract.";
pub const TOO_LARGE_TO_DRAG: &str = "Too large to drag. Press Extract instead.";
pub const COULD_NOT_STAGE: &str = "Couldn\u{2019}t get that ready to drag. Press Extract instead.";

pub fn getting_ready(items: u64) -> String {
    format!("Getting {} ready to drag\u{2026}", count(items, "item"))
}
pub const STOPPING: &str = "Stopping…";

pub fn extracted(files: u64, already_there: u64) -> String {
    let facts = format!("Extracted {}", count(files, "file"));
    match already_there {
        0 => facts,
        1 => format!("{facts}. 1 was already there."),
        n => format!("{facts}. {} were already there.", number(n)),
    }
}

pub fn extracted_one(name: &str) -> String {
    format!("Extracted {name}")
}

pub fn extracted_without_links(files: u64, links: u64) -> String {
    format!(
        "Extracted {}. Windows didn’t allow {}.",
        count(files, "file"),
        count(links, "link")
    )
}

pub fn extracted_with_problems(files: u64, total: u64, problems: u64) -> String {
    let have = if problems == 1 {
        "has a problem"
    } else {
        "have problems"
    };
    format!(
        "Extracted {} of {}. {} {have}.",
        number(files),
        count(total, "file"),
        number(problems)
    )
}

pub fn extracted_then_damaged(files: u64) -> String {
    format!(
        "Extracted {}. The archive is damaged, so the rest couldn’t be read.",
        count(files, "file")
    )
}

pub fn cancelled(done: u64, total: Option<u64>) -> String {
    match total {
        Some(total) => format!(
            "Cancelled after {} of {}",
            number(done),
            count(total, "file")
        ),
        None => format!("Cancelled after {}", count(done, "file")),
    }
}

pub fn stopped_after(files: u64) -> String {
    format!("Stopped after {}", count(files, "file"))
}

pub fn disk_full(disk: &str, done: u64, total: Option<u64>) -> String {
    let extracted = match total {
        Some(total) => format!("{} of {}", number(done), count(total, "file")),
        None => count(done, "file"),
    };
    format!("Stopped: {disk} is full. {extracted} extracted.")
}

pub fn not_writable(folder: &str) -> String {
    format!("You don’t have permission to add files to {folder}.")
}

pub fn remove_failed(path: &str, message: &str) -> String {
    format!("Stopped. {path} couldn’t be removed. {message}")
}

pub const CANT_OPEN: &str = "Can’t be opened";
pub const MOVED_OR_DELETED: &str = "This archive has been moved or deleted";

pub fn part_missing(part: Option<u32>) -> String {
    match part {
        Some(part) => format!("Part {part} is missing"),
        None => "A part is missing".to_owned(),
    }
}

pub const DROP_FOLDERS: &str = "Drop archive files, not folders";

pub fn found(results: u64) -> String {
    if results == 0 {
        "Nothing found".to_owned()
    } else {
        format!("{} found", number(results))
    }
}

pub fn no_match(query: &str) -> String {
    format!("No files match “{query}”")
}

pub const EMPTY_ARCHIVE: &str = "This archive is empty";
pub const LOCKED_CONTENTS: &str = "The file names are locked. Enter the password to see them.";

// The destination.
pub const EXTRACT_TO: &str = "Extract to";
pub const EXTRACTING_TO: &str = "Extracting to";
pub const FILES_ARE_IN: &str = "Files are in";
pub const WHAT_WAS_EXTRACTED: &str = "What was extracted is in";
pub const FOLDER_OF_EACH: &str = "The folder each archive is in";
pub const YOU_WILL_BE_ASKED: &str = "You’ll be asked";
pub const DONT_WAIT: &str = "You don’t have to wait for the list";

pub fn new_folder_because(name: &str) -> String {
    format!("A new folder, because {name} is already there.")
}

pub fn new_name_because(name: &str) -> String {
    format!("A new name, because {name} is already there.")
}

// Rows.
pub const LEFT_OUT: &str = "Left out unless you select it";
pub const HIDDEN_CHARACTERS: &str = "Name has hidden characters";
pub const UNUSUAL_CHARACTERS: &str = "Name has unusual characters";

pub fn link_to(target: &str) -> String {
    format!("link to {target}")
}

// Several archives.
pub fn archives(count_of: u64) -> String {
    count(count_of, "archive")
}

pub fn batch_totals(files: u64, unpacked: Option<u64>) -> String {
    let files = count(files, "file");
    match unpacked {
        Some(unpacked) => format!("{files}, {} unpacked", size(unpacked)),
        None => files,
    }
}

pub fn batch_extracting(current: u64, total: u64) -> String {
    format!("Extracting {} of {}", number(current), number(total))
}

pub fn batch_done(extracted: u64, total: u64, problems: u64) -> String {
    let facts = format!(
        "Extracted {} of {}",
        number(extracted),
        count(total, "archive")
    );
    match problems {
        0 => facts,
        1 => format!("{facts}. 1 has problems."),
        n => format!("{facts}. {} have problems.", number(n)),
    }
}

pub const NEEDS_PASSWORD: &str = "Needs a password";

pub fn batch_part_missing(part: Option<u32>, file: &str) -> String {
    format!("{}. Put {file} in the same folder", part_missing(part))
}

pub fn files_of(done: u64, total: Option<u64>) -> String {
    match total {
        Some(total) => format!("{} of {}", number(done), count(total, "file")),
        None => format!("{} so far", count(done, "file")),
    }
}

// Sheets.
pub const PASSWORD_HEADING: &str = "This archive needs a password";
pub const NAMES_VISIBLE: &str = "You can see the file names, but the files are locked.";
pub const NAMES_LOCKED: &str = "Even the file names are locked.";
pub const WRONG_PASSWORD: &str = "That password didn’t work. Check capitals and try again.";
pub const WRONG_OR_DAMAGED: &str = "That password didn’t work, or the archive is damaged.";

pub fn archive_needs_password(archive: &str) -> String {
    format!("“{archive}” needs a password")
}

pub fn entry_needs_another(entry: &str) -> String {
    format!("“{entry}” needs a different password")
}

pub fn clash_heading(files: u64, folder: &str) -> String {
    let are = if files == 1 { "file is" } else { "files are" };
    format!("{} {are} already in {folder}", number(files))
}

pub fn clash_body(files: u64, others: u64) -> String {
    let rest = match others {
        0 => String::new(),
        1 => "The other file isn’t affected.".to_owned(),
        n => format!("The other {} files aren’t affected.", number(n)),
    };
    // With one file there is no `all of them` to speak of.
    if files == 1 {
        return rest;
    }
    format!("Your answer applies to all of them. {rest}")
        .trim_end()
        .to_owned()
}

pub fn one_clash_heading(file: &str, folder: &str) -> String {
    format!("“{file}” is already in {folder}")
}

pub const ONE_CLASH_BODY: &str = "Your answer applies to every file that is already there.";

pub fn low_space_heading(disk: &str) -> String {
    format!("Not enough space on {disk}")
}

pub fn low_space_body(needed: u64, free: u64) -> String {
    format!(
        "These files need {} and there is {} free.",
        size(needed),
        size(free)
    )
}

pub const TRY_ANYWAY: &str = "Try anyway";

pub const LIMIT_HEADING: &str = "Stopped: this unpacks to far more than expected";
pub const LIMIT_AHEAD_HEADING: &str = "This would unpack to far more than expected";
const LIMIT_WARNING: &str = "Archives like this are often made to fill up a disk. Continue only if you trust where it came from.";

pub fn limit_body(input: u64, output: u64) -> String {
    format!(
        "{} of archive had already become {} of files. {LIMIT_WARNING}",
        size(input),
        size(output)
    )
}

pub fn limit_ahead_body(input: u64, output: u64) -> String {
    format!(
        "{} of archive would become {} of files. {LIMIT_WARNING}",
        size(input),
        size(output)
    )
}

pub fn limit_entries_body(max: u64) -> String {
    format!("It holds more than {} files. {LIMIT_WARNING}", number(max))
}

pub fn limit_records_body() -> String {
    format!("Its list of files is far longer than expected. {LIMIT_WARNING}")
}

pub const DELETE_THE_FILES: &str = "Delete the files";
pub const CONTINUE_ANYWAY: &str = "Continue anyway";

pub const MEMORY_HEADING: &str = "This archive needs a lot of memory";

pub fn memory_body(needed: u64, allowed: u64) -> String {
    format!(
        "It needs {}. The app allows itself {}.",
        size(needed),
        size(allowed)
    )
}

pub const STOP_HEADING: &str = "Stop extracting?";
pub const KEEP_GOING: &str = "Keep going";
pub const STOP_AND_CLOSE: &str = "Stop and close";

pub fn stop_body(folder: &str) -> String {
    format!("Files that are already done stay in {folder}.")
}

// Reasons beside a file.
pub const ROW_PASSWORD_REQUIRED: &str = "Needs a password";
pub const ROW_WRONG_PASSWORD: &str = "The password didn’t work for this file";
pub const ROW_CHECKSUM: &str = "Damaged. The data doesn’t match its checksum";
pub const ROW_TRUNCATED: &str = "Damaged. The end of it is missing";
pub const ROW_LINK_OUTSIDE: &str = "Blocked. The link points outside the folder";
pub const ROW_LINK_NOT_PERMITTED: &str =
    "Windows didn’t allow this link. Turn on Developer Mode to allow it";
pub const ROW_FOLDER_IN_THE_WAY: &str = "A folder with this name is in the way";
pub const ROW_FILE_IN_THE_WAY: &str = "A file is in the way";
pub const ROW_NO_SPACE: &str = "Not extracted. The disk was full";

pub fn row_method(method: &str) -> String {
    format!("Uses a compression method this app can’t read ({method})")
}

pub fn row_damaged(detail: &str) -> String {
    format!("Damaged. {}", sentence(detail))
}

pub fn row_unsupported(what: &str) -> String {
    format!("This app can’t extract {what}")
}

pub fn row_write(message: &str) -> String {
    format!("Couldn’t write this file. {message}")
}

pub fn blocked(reason: &str) -> String {
    format!("Blocked. {reason}")
}

/// Why a name is never extracted, as the list says it before anything is extracted.
pub fn unsafe_reason(reason: UnsafeReason) -> &'static str {
    match reason {
        UnsafeReason::ParentComponent => "It would be written outside the folder",
        UnsafeReason::AbsolutePath => "It has a fixed location on the disk",
        UnsafeReason::DriveOrDevice => "It names a drive or device",
        UnsafeReason::ColonInName => "It contains a colon",
        UnsafeReason::ReservedName => "This name is reserved by Windows",
        UnsafeReason::TrailingDotOrSpace => "It ends in a dot or a space",
        UnsafeReason::InvalidCharacter => "It contains a character Windows doesn’t allow",
        UnsafeReason::EmptyName => "It has no name",
        UnsafeReason::TooLong => "Its name is too long",
        UnsafeReason::ThroughLink => "It would be written through a link",
        UnsafeReason::AbsoluteLinkTarget
        | UnsafeReason::LinkOutsideDestination
        | UnsafeReason::LinkLoop => "The link points outside the folder",
        _ => "It is not safe to write",
    }
}

// What a screen reader hears for a row.
pub const SPOKEN_FOLDER: &str = "folder";
pub const SPOKEN_LINK: &str = "link";
pub const SPOKEN_BLOCKED: &str = "blocked";
pub const SPOKEN_LOCKED: &str = "locked";

/// `14.2 megabytes`, from `14.2 MB`.
pub fn spoken_size(shown: &str) -> String {
    let Some((value, unit)) = shown.rsplit_once(' ') else {
        return shown.to_owned();
    };
    let unit = match unit {
        "B" => "bytes",
        "KB" => "kilobytes",
        "MB" => "megabytes",
        "GB" => "gigabytes",
        "TB" => "terabytes",
        other => other,
    };
    format!("{value} {unit}")
}

pub fn spoken_level(level: u64) -> String {
    format!("level {level}")
}

// Pages.
pub const NOT_AN_ARCHIVE: &str = "This isn’t an archive Tinker Archive can read";
pub const WEB_PAGE: &str = "This is a web page, not an archive";
pub const WEB_PAGE_BODY: &str = "The download may have needed you to sign in. Open the link in a browser and download it again.";
pub const DAMAGED: &str = "This archive is damaged";
pub const DAMAGED_HINT: &str = "Downloading or copying it again is the most likely fix.";
pub const TRUNCATED_BODY: &str =
    "The end of the file is missing. This usually means the download stopped early.";
pub const METHOD_HEADING: &str = "This archive uses a method this app can’t read";
pub const CANT_READ: &str = "This archive can’t be read";
pub const CANT_READ_HINT: &str = "Check that the disk is connected and that you have access.";
pub const NO_RAR: &str = "This copy of Tinker Archive was built without RAR support.";

const FORMATS: &str = "Tinker Archive reads ZIP, 7z, RAR, tar and gzip.";

pub fn not_an_archive_body(guess: Option<&str>) -> String {
    match guess {
        Some(guess) => format!("It looks like {guess}. {FORMATS}"),
        None => FORMATS.to_owned(),
    }
}

pub fn method_body(method: &str) -> String {
    format!("The method is {method}. Another tool, such as 7-Zip, may open it.")
}

pub fn part_missing_body(file: &str) -> String {
    format!("Put {file} in the same folder as the others, then try again.")
}

/// The headings of the file manager's part of Settings.
pub const IN_EXPLORER: &str = "In Explorer";
pub const IN_FILE_MANAGER: &str = "In the file manager";

/// The note below its boxes, or nothing.
pub fn shell_note(note: &Note) -> String {
    match note {
        Note::Nothing => String::new(),
        Note::Windows11 => "Windows 11 shows these under Show more options.".to_owned(),
        Note::Added(managers) => {
            let names: Vec<&str> = managers
                .iter()
                .map(|manager| match manager {
                    FileManager::Files => "Files",
                    FileManager::Dolphin => "Dolphin",
                    FileManager::Nemo => "Nemo",
                    FileManager::Thunar => "Thunar",
                })
                .collect();
            let list = match names.split_last() {
                None => return String::new(),
                Some((only, [])) => (*only).to_owned(),
                Some((last, others)) => format!("{} and {last}", others.join(", ")),
            };
            let mut note = format!("Added to {list}.");
            if managers.contains(&FileManager::Files) {
                note.push_str(" In Files they are under Scripts.");
            }
            if managers.contains(&FileManager::Thunar) {
                note.push_str(" Thunar shows them after it restarts.");
            }
            note
        }
    }
}

/// The note when a box could not be ticked or unticked, with the system's message.
pub fn could_not_change(message: &str) -> String {
    format!("That couldn’t be changed. {message}")
}

/// An engine message as a sentence: a capital first, a full stop last.
pub fn sentence(text: &str) -> String {
    let mut chars = text.trim().chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut sentence: String = first.to_uppercase().chain(chars).collect();
    if !sentence.ends_with(['.', '!', '?', '…']) {
        sentence.push('.');
    }
    sentence
}

// The rest of the window.
pub fn and_more(others: u64) -> String {
    format!("and {} more", number(others))
}

pub fn percent_read(percent: u64) -> String {
    format!("{percent} percent read")
}

pub fn percent(percent: u64) -> String {
    format!("{percent} percent")
}

pub fn paused_at(percent: u64) -> String {
    format!("Paused at {percent} percent")
}

pub fn stopped_at(percent: u64) -> String {
    format!("Stopped at {percent} percent")
}

pub const FINISHED: &str = "Finished";
pub const FINISHED_WITH_PROBLEMS: &str = "Finished with problems";
pub const PICK_ARCHIVES: &str = "Open archives";
pub const PICK_FOLDER: &str = "Choose where to extract";
pub const PICK_FIXED_FOLDER: &str = "Always extract to";
pub const FILTER_ARCHIVES: &str = "Archives";
pub const FILTER_ALL: &str = "All files";

/// Gives the interface its fixed words.
pub fn fill(words: crate::ui::Words<'_>) {
    let formats = if cfg!(feature = "rar") {
        "ZIP, 7z, RAR, tar and gzip"
    } else {
        "ZIP, 7z, tar and gzip"
    };
    words.set_app(APP.into());
    words.set_drop_here("Drop an archive here".into());
    words.set_open_an_archive_heading("Open an archive".into());
    words.set_formats(formats.into());
    words.set_open_an_archive(OPEN_AN_ARCHIVE.into());
    words.set_file_menu("File".into());
    words.set_edit_menu("Edit".into());
    words.set_cut("Cut".into());
    words.set_copy("Copy".into());
    words.set_paste("Paste".into());
    words.set_help_menu("Help".into());
    words.set_open("Open…".into());
    words.set_extract_all(EXTRACT_ALL.into());
    words.set_extract_selected("Extract selected".into());
    words.set_change_folder("Change folder…".into());
    words.set_close_window("Close window".into());
    words.set_settings_item("Settings…".into());
    words.set_quit(format!("Quit {APP}").into());
    words.set_select_all("Select all".into());
    words.set_find("Find".into());
    words.set_about(format!("About {APP}").into());
    words.set_menu("Menu".into());
    words.set_open_all_inside("Open all inside".into());
    words.set_close_all_folders("Close all folders".into());
    words.set_copy_details("Copy details".into());
    words.set_clear_selection("Clear selection".into());
    words.set_change_destination("Change where files go".into());
    words.set_find_in_archive("Find in this archive".into());
    words.set_clear_search("Clear search".into());
    words.set_name("Name".into());
    words.set_size("Size".into());
    words.set_modified("Modified".into());
    words.set_sort_by_prefix("Sort by ".into());
    words.set_sorted_ascending(", sorted ascending".into());
    words.set_sorted_descending(", sorted descending".into());
    words.set_contents_of("Contents of ".into());
    words.set_password("Password".into());
    words.set_show_password("Show password".into());
    words.set_hide_password("Hide password".into());
    words.set_unlock("Unlock".into());
    words.set_skip_archive("Skip this archive".into());
    words.set_cancel(CANCEL.into());
    words.set_try_on_others("Try this password on the other archives".into());
    words.set_keep_both("Keep both".into());
    words.set_keep_both_body("New files get a number, like ".into());
    words.set_skip("Skip".into());
    words.set_skip_body("Extract only the files that aren’t there yet".into());
    words.set_replace("Replace".into());
    words.set_replace_body("Overwrite the existing files. This can’t be undone".into());
    words.set_settings("Settings".into());
    words.set_extract_to(EXTRACT_TO.into());
    words.set_beside_archive("The folder the archive is in".into());
    words.set_ask_each_time("Ask me each time".into());
    words.set_always_prefix("Always ".into());
    words.set_always_unset("Always the same folder".into());
    words.set_choose("Choose…".into());
    words.set_when_finished("When extraction finishes".into());
    words.set_keep_open("Keep the window open".into());
    words.set_show_and_close(format!("Show the files in {EXPLORER} and close").into());
    words.set_offer_opening("Offer this app for opening archives".into());
    words.set_here_in_menu("“Extract here” in the right-click menu".into());
    words.set_folder_in_menu("“Extract to folder” in the right-click menu".into());
    words.set_default_apps("Default apps…".into());
    words.set_close("Close".into());
    words.set_licences("Licences".into());
    words.set_version_line(
        format!(
            "Version {}. Free and open source, MIT licence.",
            env!("CARGO_PKG_VERSION")
        )
        .into(),
    );
}
