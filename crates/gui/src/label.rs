//! What a window says, from what it is showing: the mat, the sheet and the page. Pure functions, tested below for
//! every row of docs/design/gui.md, section 12.

use slint::SharedString;

use crate::state::*;
use crate::strings as s;
use crate::ui::{LabelText, SheetKind};

/// Nothing to draw before the facts, a tick, a warning, or a cross.
const DONE: i32 = 1;
const ATTENTION: i32 = 2;
const STOPPED: i32 = 3;

/// The mat.
pub fn label(state: &WindowState) -> LabelText {
    let mut label = Label::default();
    match state {
        WindowState::Empty { folder_dropped } => {
            label.primary = s::OPEN_AN_ARCHIVE.into();
            if *folder_dropped {
                label.facts = s::DROP_FOLDERS.into();
            }
        }
        WindowState::Archive {
            name,
            stage,
            folder_dropped,
        } => {
            label.title_stem.clone_from(&name.stem);
            label.title_ext.clone_from(&name.ext);
            archive(&mut label, stage);
            if *folder_dropped && !state.running() {
                label.facts = s::DROP_FOLDERS.into();
            }
        }
        WindowState::Batch { archives, stage } => {
            label.title_stem = s::archives(*archives);
            batch(&mut label, stage);
        }
    }
    label.into_slint()
}

/// The fields of `LabelText`, with Rust's strings and the values that idle has.
struct Label {
    title_stem: String,
    title_ext: String,
    facts: String,
    mark: i32,
    dest_lead: String,
    dest_parent: String,
    dest_leaf: String,
    dest_full: String,
    dest_note: String,
    note_action: String,
    change_text: String,
    primary: String,
    primary_quiet: bool,
    primary_enabled: bool,
    secondary: String,
    clear_text: String,
    progress: f32,
    unknown: bool,
    spoken: String,
}

impl Default for Label {
    fn default() -> Self {
        Self {
            title_stem: String::new(),
            title_ext: String::new(),
            facts: String::new(),
            mark: 0,
            dest_lead: String::new(),
            dest_parent: String::new(),
            dest_leaf: String::new(),
            dest_full: String::new(),
            dest_note: String::new(),
            note_action: String::new(),
            change_text: String::new(),
            primary: String::new(),
            primary_quiet: false,
            primary_enabled: true,
            secondary: String::new(),
            clear_text: String::new(),
            progress: -1.0,
            unknown: false,
            spoken: String::new(),
        }
    }
}

impl Label {
    fn into_slint(self) -> LabelText {
        let shared = |text: String| SharedString::from(text.as_str());
        LabelText {
            title_stem: shared(self.title_stem),
            title_ext: shared(self.title_ext),
            facts: shared(self.facts),
            mark: self.mark,
            dest_lead: shared(self.dest_lead),
            dest_parent: shared(self.dest_parent),
            dest_leaf: shared(self.dest_leaf),
            dest_full: shared(self.dest_full),
            dest_note: shared(self.dest_note),
            note_action: shared(self.note_action),
            change_text: shared(self.change_text),
            primary: shared(self.primary),
            primary_quiet: self.primary_quiet,
            primary_enabled: self.primary_enabled,
            secondary: shared(self.secondary),
            clear_text: shared(self.clear_text),
            progress: self.progress,
            unknown: self.unknown,
            spoken: shared(self.spoken),
        }
    }

    fn destination(&mut self, lead: &str, to: &Destination) {
        self.dest_lead = lead.into();
        if to.ask {
            self.dest_parent = s::YOU_WILL_BE_ASKED.into();
            return;
        }
        self.dest_parent.clone_from(&to.path.parent);
        self.dest_leaf.clone_from(&to.path.leaf);
        self.dest_full.clone_from(&to.path.full);
    }

    /// The destination before a job: it can be changed, and says if a name is taken.
    fn planned(&mut self, to: &Destination) {
        self.destination(s::EXTRACT_TO, to);
        self.change_text = s::CHANGE.into();
        if let Some(taken) = &to.taken {
            if taken.is_file {
                self.dest_note = s::new_name_because(&taken.name);
            } else {
                self.dest_note = s::new_folder_because(&taken.name);
                self.note_action = s::USE_THAT_ONE.into();
            }
        }
    }

    fn selection(&mut self, selected: Selected) {
        self.facts = s::selected(selected.items, selected.bytes);
        self.clear_text = s::CLEAR.into();
        self.primary = s::extract_items(selected.items, selected.one_is_a_file);
    }

    fn cancel_button(&mut self) {
        self.primary = s::CANCEL.into();
        self.primary_quiet = true;
    }

    /// The mat behind a sheet that asks something: no buttons, and no links.
    fn asking(&mut self) {
        self.primary.clear();
        self.secondary.clear();
        self.change_text.clear();
        self.note_action.clear();
        self.clear_text.clear();
    }
}

fn percent(progress: f32) -> u64 {
    (progress.clamp(0.0, 1.0) * 100.0) as u64
}

fn archive(label: &mut Label, stage: &Stage) {
    match stage {
        Stage::Opening { slow, to, password } => {
            label.planned(to);
            label.primary = s::EXTRACT_ALL.into();
            if *slow {
                label.facts = s::OPENING.into();
                label.unknown = true;
            }
            if password.is_some() {
                label.asking();
                label.unknown = false;
                label.facts.clear();
            }
        }
        Stage::Reading {
            files,
            read,
            slow,
            to,
            selected,
        } => {
            label.planned(to);
            label.primary = s::EXTRACT_ALL.into();
            label.facts = s::reading(*files);
            match read {
                Some(read) => {
                    label.progress = *read;
                    label.spoken = s::percent_read(percent(*read));
                }
                None => label.unknown = true,
            }
            if *slow && label.dest_note.is_empty() {
                label.dest_note = s::DONT_WAIT.into();
            }
            if let Some(selected) = selected {
                label.selection(*selected);
            }
        }
        Stage::Browsing {
            listing,
            to,
            selected,
            question,
            drag,
        } => {
            browsing(label, listing, to, *selected, question.is_some());
            if let Some(note) = drag {
                label.facts = match note {
                    DragNote::Getting(items) => s::getting_ready(*items),
                    DragNote::Ready => s::READY_TO_DRAG.into(),
                    DragNote::TooLarge => s::TOO_LARGE_TO_DRAG.into(),
                    DragNote::Failed => s::COULD_NOT_STAGE.into(),
                };
            }
        }
        Stage::Locked { format } => {
            label.facts = s::facts_locked(format);
            label.primary = s::ENTER_PASSWORD.into();
        }
        Stage::Running(running) => self::running(label, running),
        Stage::Finished(finished) => {
            label.facts = match &finished.single {
                Some(name) => s::extracted_one(name),
                None if finished.links_refused > 0 => {
                    s::extracted_without_links(finished.files, finished.links_refused)
                }
                None => s::extracted(finished.files, finished.already_there),
            };
            label.mark = if finished.links_refused > 0 {
                ATTENTION
            } else {
                DONE
            };
            label.progress = 1.0;
            label.spoken = s::FINISHED.into();
            label.destination(s::FILES_ARE_IN, &finished.to);
            label.primary = s::show_in_explorer();
        }
        Stage::Cancelled {
            done,
            total,
            created,
            to,
        } => {
            label.facts = s::cancelled(*done, *total);
            label.mark = STOPPED;
            label.primary = s::EXTRACT_ALL.into();
            if *created {
                label.destination(s::WHAT_WAS_EXTRACTED, to);
                label.secondary = s::DELETE_THOSE_FILES.into();
            } else {
                label.destination(s::EXTRACT_TO, to);
            }
        }
        Stage::Problems(problems) => {
            label.facts = match &problems.single {
                Some(reason) => reason.clone(),
                None if problems.damaged => s::extracted_then_damaged(problems.files),
                None => {
                    s::extracted_with_problems(problems.files, problems.total, problems.problems)
                }
            };
            label.mark = ATTENTION;
            label.progress = 1.0;
            label.spoken = s::FINISHED_WITH_PROBLEMS.into();
            label.destination(s::FILES_ARE_IN, &problems.to);
            label.primary = s::show_in_explorer();
            label.secondary = s::BACK_TO_CONTENTS.into();
        }
        Stage::DiskFull {
            disk,
            done,
            total,
            progress,
            created,
            to,
        } => {
            label.facts = s::disk_full(disk, *done, *total);
            label.mark = STOPPED;
            if let Some(progress) = progress {
                label.progress = *progress;
                label.spoken = s::stopped_at(percent(*progress));
            }
            label.destination(s::WHAT_WAS_EXTRACTED, to);
            label.primary = s::TRY_AGAIN.into();
            if *created {
                label.secondary = s::DELETE_THOSE_FILES.into();
            }
        }
        Stage::Limit {
            done, created, to, ..
        } => {
            label.facts = s::stopped_after(*done);
            label.mark = STOPPED;
            let lead = if *created {
                s::WHAT_WAS_EXTRACTED
            } else {
                s::EXTRACT_TO
            };
            label.destination(lead, to);
        }
        Stage::NotWritable { folder, to } => {
            label.facts = s::not_writable(folder);
            label.mark = ATTENTION;
            label.destination(s::EXTRACT_TO, to);
            label.primary = s::CHOOSE_ANOTHER_FOLDER.into();
        }
        Stage::RemoveFailed { path, message, to } => {
            label.facts = s::remove_failed(path, message);
            label.mark = STOPPED;
            label.destination(s::WHAT_WAS_EXTRACTED, to);
            label.primary = s::show_in_explorer();
        }
        Stage::CantOpen(_) => {
            label.facts = s::CANT_OPEN.into();
            label.mark = STOPPED;
            label.primary = s::OPEN_ANOTHER.into();
            label.primary_quiet = true;
        }
        Stage::MissingPart { part, .. } => {
            label.facts = s::part_missing(*part);
            label.mark = STOPPED;
            label.primary = s::TRY_AGAIN.into();
        }
        Stage::Removed => {
            label.facts = s::MOVED_OR_DELETED.into();
            label.mark = STOPPED;
            label.primary = s::OPEN_ANOTHER.into();
            label.primary_quiet = true;
        }
    }
}

fn browsing(
    label: &mut Label,
    listing: &Listing,
    to: &Destination,
    selected: Option<Selected>,
    asking: bool,
) {
    if listing.empty && listing.problem.is_none() {
        label.facts = s::facts_empty(listing.format);
        return;
    }
    label.planned(to);
    let extractable = listing.files;
    match listing.problem {
        Some(ListProblem::Damaged) => {
            label.facts = s::damaged_after(listing.files);
            label.mark = ATTENTION;
            label.primary = s::extract_files(extractable);
        }
        Some(ListProblem::Limit) => {
            label.facts = s::stopped_reading(listing.files);
            label.mark = ATTENTION;
            label.primary = s::EXTRACT_ALL.into();
        }
        None => {
            label.facts = s::facts(
                listing.format,
                listing.files + listing.unsafe_items,
                listing.unpacked,
                listing.locked,
            );
            label.primary = s::EXTRACT_ALL.into();
            if listing.unsafe_items > 0 {
                label.facts = s::facts_unsafe(&label.facts, listing.unsafe_items);
                label.mark = ATTENTION;
                label.primary = if extractable > 0 {
                    s::extract_files(extractable)
                } else {
                    String::new()
                };
            }
        }
    }
    if let Some(selected) = selected {
        label.selection(selected);
        label.mark = 0;
    }
    if asking {
        label.asking();
    }
}

fn running(label: &mut Label, running: &Running) {
    label.destination(s::EXTRACTING_TO, &running.to);
    label.cancel_button();
    match running.progress {
        Some(progress) => {
            label.progress = progress;
            label.spoken = s::percent(percent(progress));
        }
        None => label.unknown = true,
    }
    label.facts = match running.phase {
        Phase::Waiting => {
            label.progress = 0.0;
            label.unknown = false;
            s::WAITING_TO_START.into()
        }
        Phase::Stopping => {
            label.primary_enabled = false;
            s::STOPPING.into()
        }
        Phase::Going => s::extracting(running.done, running.total, running.left),
    };
    if let Some(JobQuestion::Clash(_)) = running.question {
        label.facts = s::WAITING_FOR_ANSWER.into();
        label.unknown = false;
        label.progress = running.progress.unwrap_or(0.0);
        label.spoken = s::paused_at(percent(label.progress));
    }
}

fn batch(label: &mut Label, stage: &BatchStage) {
    let each = |label: &mut Label, lead: &str, to: &Option<Destination>| match to {
        Some(to) => label.destination(lead, to),
        None => {
            label.dest_lead = lead.into();
            label.dest_parent = s::FOLDER_OF_EACH.into();
        }
    };
    match stage {
        BatchStage::Ready {
            files,
            unpacked,
            to,
            question,
        } => {
            label.facts = s::batch_totals(*files, *unpacked);
            each(label, s::EXTRACT_TO, to);
            label.change_text = s::CHANGE.into();
            label.primary = s::EXTRACT_ALL.into();
            if question.is_some() {
                label.asking();
            }
        }
        BatchStage::Running {
            current,
            total,
            progress,
            phase,
            to,
            question,
        } => {
            each(label, s::EXTRACTING_TO, to);
            label.cancel_button();
            match progress {
                Some(progress) => {
                    label.progress = *progress;
                    label.spoken = s::percent(percent(*progress));
                }
                None => label.unknown = true,
            }
            label.facts = match phase {
                Phase::Waiting => s::WAITING_TO_START.into(),
                Phase::Stopping => {
                    label.primary_enabled = false;
                    s::STOPPING.into()
                }
                Phase::Going => s::batch_extracting(*current, *total),
            };
            if let Some(JobQuestion::Clash(_)) = question {
                label.facts = s::WAITING_FOR_ANSWER.into();
            }
        }
        BatchStage::Done {
            extracted,
            total,
            problems,
            to,
        } => {
            label.facts = s::batch_done(*extracted, *total, *problems);
            label.mark = if *problems > 0 { ATTENTION } else { DONE };
            label.progress = 1.0;
            label.spoken = s::FINISHED.into();
            each(label, s::FILES_ARE_IN, to);
            if *extracted > 0 {
                label.primary = s::show_in_explorer();
            }
        }
        BatchStage::Cancelled { done, created, to } => {
            label.facts = s::cancelled(*done, None);
            label.mark = STOPPED;
            label.primary = s::EXTRACT_ALL.into();
            if *created {
                each(label, s::WHAT_WAS_EXTRACTED, to);
                label.secondary = s::DELETE_THOSE_FILES.into();
            } else {
                each(label, s::EXTRACT_TO, to);
            }
        }
    }
}

/// A sheet that asks something, as `AppWindow`'s `sheet-*` properties.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetText {
    pub kind: SheetKind,
    pub heading: String,
    pub body: String,
    pub example: String,
    pub wrong: String,
    pub confirm: String,
    pub other: String,
    pub cancel: String,
    pub several: bool,
}

impl SheetText {
    fn new(kind: SheetKind, heading: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            kind,
            heading: heading.into(),
            body: body.into(),
            example: String::new(),
            wrong: String::new(),
            confirm: String::new(),
            other: String::new(),
            cancel: String::new(),
            several: false,
        }
    }

    fn password(question: &PasswordQuestion) -> Self {
        let mut sheet = Self::new(SheetKind::Password, &*question.heading, &*question.body);
        sheet.wrong = question.wrong.unwrap_or_default().into();
        sheet.several = question.several;
        sheet
    }

    /// `cancel` is empty while a job runs, when `Cancel` is on the mat.
    fn clash(question: &ClashQuestion, cancel: &str) -> Self {
        let (heading, body, example) = match question {
            ClashQuestion::All {
                files,
                others,
                folder,
                example,
            } => (
                s::clash_heading(*files, folder),
                s::clash_body(*files, *others),
                example,
            ),
            ClashQuestion::One {
                file,
                folder,
                example,
            } => (
                s::one_clash_heading(file, folder),
                s::ONE_CLASH_BODY.to_owned(),
                example,
            ),
        };
        let mut sheet = Self::new(SheetKind::Conflict, heading, body);
        sheet.example.clone_from(example);
        sheet.cancel = cancel.into();
        sheet
    }

    fn notice(heading: &str, body: String, confirm: &str, other: &str, cancel: &str) -> Self {
        let mut sheet = Self::new(SheetKind::Notice, heading, body);
        sheet.confirm = confirm.into();
        sheet.other = other.into();
        sheet.cancel = cancel.into();
        sheet
    }

    fn preflight(question: &Preflight) -> Self {
        match question {
            Preflight::Clash(clash) => Self::clash(clash, s::CANCEL),
            Preflight::Password(password) => Self::password(password),
            Preflight::LowSpace { disk, needed, free } => Self::notice(
                &s::low_space_heading(disk),
                s::low_space_body(*needed, *free),
                s::CHOOSE_ANOTHER_FOLDER,
                s::TRY_ANYWAY,
                s::CANCEL,
            ),
        }
    }

    fn job(question: &JobQuestion) -> Self {
        match question {
            JobQuestion::Password(password) => Self::password(password),
            JobQuestion::Clash(clash) => Self::clash(clash, ""),
            JobQuestion::Close { folder } => Self::notice(
                s::STOP_HEADING,
                s::stop_body(folder),
                s::KEEP_GOING,
                s::STOP_AND_CLOSE,
                "",
            ),
        }
    }

    fn limit(question: LimitQuestion) -> Self {
        let body = match question {
            LimitQuestion::Output {
                input,
                output,
                ahead: false,
            } => {
                return Self::notice(
                    s::LIMIT_HEADING,
                    s::limit_body(input, output),
                    s::DELETE_THE_FILES,
                    s::CONTINUE_ANYWAY,
                    "",
                );
            }
            LimitQuestion::Output { input, output, .. } => s::limit_ahead_body(input, output),
            LimitQuestion::Entries { max } => {
                return Self::notice(
                    s::LIMIT_HEADING,
                    s::limit_entries_body(max),
                    s::DELETE_THE_FILES,
                    s::CONTINUE_ANYWAY,
                    "",
                );
            }
            LimitQuestion::Records => s::limit_records_body(),
            LimitQuestion::Memory { needed, allowed } => {
                return Self::notice(
                    s::MEMORY_HEADING,
                    s::memory_body(needed, allowed),
                    s::CANCEL,
                    s::CONTINUE_ANYWAY,
                    "",
                );
            }
        };
        // Nothing was written, so the safe answer is to leave it so.
        Self::notice(
            s::LIMIT_AHEAD_HEADING,
            body,
            s::CANCEL,
            s::CONTINUE_ANYWAY,
            "",
        )
    }
}

/// The sheet that goes with a state, if it asks something.
pub fn sheet(state: &WindowState) -> Option<SheetText> {
    match state {
        WindowState::Empty { .. } => None,
        WindowState::Archive { stage, .. } => match stage {
            Stage::Opening {
                password: Some(password),
                ..
            } => Some(SheetText::password(password)),
            Stage::Browsing {
                question: Some(question),
                ..
            } => Some(SheetText::preflight(question)),
            Stage::Running(Running {
                question: Some(question),
                ..
            }) => Some(SheetText::job(question)),
            Stage::Limit { question, .. } => Some(SheetText::limit(*question)),
            _ => None,
        },
        WindowState::Batch { stage, .. } => match stage {
            BatchStage::Ready {
                question: Some(question),
                ..
            } => Some(SheetText::preflight(question)),
            BatchStage::Running {
                question: Some(question),
                ..
            } => Some(SheetText::job(question)),
            _ => None,
        },
    }
}

/// The page that takes the place of the contents.
pub fn page(state: &WindowState) -> Option<Page> {
    let WindowState::Archive { stage, .. } = state else {
        return None;
    };
    match stage {
        Stage::CantOpen(page) => Some(page.clone()),
        Stage::MissingPart { part, file } => Some(Page {
            heading: s::part_missing(*part),
            body: s::part_missing_body(file),
            hint: String::new(),
        }),
        _ => None,
    }
}

/// What an empty list says.
pub fn empty_text(state: &WindowState) -> &'static str {
    match state {
        WindowState::Archive {
            stage: Stage::Browsing { listing, .. },
            ..
        } if listing.empty && listing.problem.is_none() => s::EMPTY_ARCHIVE,
        WindowState::Archive {
            stage: Stage::Locked { .. },
            ..
        } => s::LOCKED_CONTENTS,
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::PathText;

    fn to(leaf: &str) -> Destination {
        Destination {
            path: PathText {
                parent: "Downloads".into(),
                leaf: leaf.into(),
                full: format!("/u/Downloads/{leaf}"),
            },
            ..Destination::default()
        }
    }

    fn archive(stage: Stage) -> WindowState {
        WindowState::Archive {
            name: Name {
                stem: "Iceland trip".into(),
                ext: ".zip".into(),
            },
            stage,
            folder_dropped: false,
        }
    }

    fn zip() -> Listing {
        Listing {
            format: "ZIP",
            files: 1284,
            unpacked: Some(3_200_000_000),
            ..Listing::default()
        }
    }

    fn browsing(listing: Listing, selected: Option<Selected>) -> WindowState {
        archive(Stage::Browsing {
            listing,
            to: to("Iceland trip"),
            selected,
            question: None,
            drag: None,
        })
    }

    fn job(phase: Phase, question: Option<JobQuestion>) -> WindowState {
        archive(Stage::Running(Running {
            done: 412,
            total: Some(1284),
            left: Some(20),
            progress: Some(0.36),
            phase,
            to: to("Iceland trip"),
            question,
        }))
    }

    /// Facts, main button, second button.
    fn row(state: &WindowState) -> (String, String, String) {
        let label = label(state);
        (
            label.facts.into(),
            label.primary.into(),
            label.secondary.into(),
        )
    }

    fn expect(state: &WindowState, facts: &str, main: &str, second: &str) {
        assert_eq!(
            row(state),
            (facts.to_owned(), main.to_owned(), second.to_owned()),
            "{state:?}"
        );
    }

    #[test]
    fn empty_and_dropped_folder() {
        expect(
            &WindowState::Empty {
                folder_dropped: false,
            },
            "",
            "Open an archive…",
            "",
        );
        let mut state = browsing(zip(), None);
        if let WindowState::Archive { folder_dropped, .. } = &mut state {
            *folder_dropped = true;
        }
        assert_eq!(label(&state).facts, "Drop archive files, not folders");
    }

    #[test]
    fn opening_shows_nothing_until_it_is_slow() {
        let opening = |slow| {
            archive(Stage::Opening {
                slow,
                to: to("Iceland trip"),
                password: None,
            })
        };
        expect(&opening(false), "", "Extract all", "");
        expect(&opening(true), "Opening…", "Extract all", "");
        assert!(label(&opening(true)).unknown);
        assert!(!label(&opening(false)).unknown);
    }

    #[test]
    fn reading_a_whole_archive() {
        let state = archive(Stage::Reading {
            files: 41_200,
            read: Some(0.38),
            slow: true,
            to: to("server-backup"),
            selected: None,
        });
        expect(&state, "Reading, 41,200 files so far", "Extract all", "");
        let label = label(&state);
        assert_eq!(label.progress, 0.38);
        assert_eq!(label.spoken, "38 percent read");
        assert_eq!(label.dest_note, "You don’t have to wait for the list");
    }

    #[test]
    fn browsing_and_name_taken() {
        let state = browsing(zip(), None);
        expect(
            &state,
            "ZIP, 1,284 files, 3.2 GB unpacked",
            "Extract all",
            "",
        );
        let idle = label(&state);
        assert_eq!(idle.dest_lead, "Extract to");
        assert_eq!(idle.change_text, "Change…");
        assert_eq!(idle.progress, -1.0);

        let locked = Listing {
            locked: true,
            unpacked: None,
            ..zip()
        };
        assert_eq!(
            label(&browsing(locked, None)).facts,
            "ZIP, 1,284 files, locked"
        );

        let mut taken = to("Iceland trip (1)");
        taken.taken = Some(Taken {
            name: "Iceland trip".into(),
            is_file: false,
        });
        let state = archive(Stage::Browsing {
            listing: zip(),
            to: taken.clone(),
            selected: None,
            question: None,
            drag: None,
        });
        let folder = label(&state);
        assert_eq!(
            folder.dest_note,
            "A new folder, because Iceland trip is already there."
        );
        assert_eq!(folder.note_action, "Use that one");

        taken.taken = Some(Taken {
            name: "report.pdf".into(),
            is_file: true,
        });
        let state = archive(Stage::Browsing {
            listing: zip(),
            to: taken,
            selected: None,
            question: None,
            drag: None,
        });
        let file = label(&state);
        assert_eq!(
            file.dest_note,
            "A new name, because report.pdf is already there."
        );
        assert_eq!(file.note_action, "");
    }

    #[test]
    fn selection() {
        let two = Selected {
            items: 2,
            bytes: Some(663_000_000),
            one_is_a_file: false,
        };
        let state = browsing(zip(), Some(two));
        expect(&state, "2 items selected, 663 MB.", "Extract 2 items", "");
        assert_eq!(label(&state).clear_text, "Clear");
        for (one_is_a_file, main) in [(true, "Extract 1 file"), (false, "Extract 1 item")] {
            let one = Selected {
                items: 1,
                bytes: None,
                one_is_a_file,
            };
            expect(&browsing(zip(), Some(one)), "1 item selected.", main, "");
        }
    }

    #[test]
    fn an_empty_archive_has_no_main_button() {
        let empty = Listing {
            format: "ZIP",
            empty: true,
            ..Listing::default()
        };
        let state = browsing(empty, None);
        expect(&state, "ZIP, empty", "", "");
        assert_eq!(empty_text(&state), "This archive is empty");
    }

    #[test]
    fn locked_names_offer_the_password_again() {
        let state = archive(Stage::Locked { format: "7z" });
        expect(&state, "7z, locked", "Enter password…", "");
        assert_eq!(
            empty_text(&state),
            "The file names are locked. Enter the password to see them."
        );
    }

    #[test]
    fn extracting_and_cancelling() {
        let state = job(Phase::Going, None);
        expect(
            &state,
            "412 of 1,284 files, about 20 seconds left",
            "Cancel",
            "",
        );
        let going = label(&state);
        assert!(going.primary_quiet && going.primary_enabled);
        assert_eq!(going.dest_lead, "Extracting to");
        assert_eq!(going.spoken, "36 percent");
        assert_eq!(going.change_text, "");

        let stopping = job(Phase::Stopping, None);
        expect(&stopping, "Stopping…", "Cancel", "");
        assert!(!label(&stopping).primary_enabled);
        expect(&job(Phase::Waiting, None), "Waiting to start", "Cancel", "");
    }

    #[test]
    fn finished() {
        let finished = |already_there, links_refused, single: Option<&str>| {
            archive(Stage::Finished(Finished {
                files: 1284,
                already_there,
                links_refused,
                single: single.map(str::to_owned),
                to: to("Iceland trip"),
            }))
        };
        let show = s::show_in_explorer();
        expect(&finished(0, 0, None), "Extracted 1,284 files", &show, "");
        let done = label(&finished(0, 0, None));
        assert_eq!((done.progress, done.mark), (1.0, DONE));
        assert_eq!(done.dest_lead, "Files are in");
        expect(
            &finished(12, 0, None),
            "Extracted 1,284 files. 12 were already there.",
            &show,
            "",
        );
        expect(
            &finished(0, 2, None),
            "Extracted 1,284 files. Windows didn’t allow 2 links.",
            &show,
            "",
        );
        expect(&finished(0, 0, Some("a.pdf")), "Extracted a.pdf", &show, "");
    }

    #[test]
    fn cancelled_offers_to_delete_only_what_was_made() {
        let cancelled = |created| {
            archive(Stage::Cancelled {
                done: 412,
                total: Some(1284),
                created,
                to: to("Iceland trip"),
            })
        };
        expect(
            &cancelled(true),
            "Cancelled after 412 of 1,284 files",
            "Extract all",
            "Delete those files",
        );
        expect(
            &cancelled(false),
            "Cancelled after 412 of 1,284 files",
            "Extract all",
            "",
        );
    }

    #[test]
    fn partly_failed() {
        let problems = |damaged, single: Option<&str>| {
            archive(Stage::Problems(Problems {
                files: 1281,
                total: 1284,
                problems: 3,
                damaged,
                single: single.map(str::to_owned),
                to: to("Iceland trip"),
            }))
        };
        let show = s::show_in_explorer();
        expect(
            &problems(false, None),
            "Extracted 1,281 of 1,284 files. 3 have problems.",
            &show,
            "Back to contents",
        );
        expect(
            &problems(true, None),
            "Extracted 1,281 files. The archive is damaged, so the rest couldn’t be read.",
            &show,
            "Back to contents",
        );
        expect(
            &problems(false, Some("Needs a password")),
            "Needs a password",
            &show,
            "Back to contents",
        );
    }

    #[test]
    fn a_single_clash_is_not_spoken_of_as_several() {
        assert_eq!(s::clash_body(1, 0), "");
        assert_eq!(s::clash_body(1, 1), "The other file isn’t affected.");
        assert_eq!(s::clash_body(2, 0), "Your answer applies to all of them.");
        assert_eq!(
            s::clash_body(2, 3),
            "Your answer applies to all of them. The other 3 files aren’t affected."
        );
    }

    #[test]
    fn password_and_clash_sheets_leave_no_main_button_but_cancel() {
        let password = PasswordQuestion {
            heading: "This archive needs a password".into(),
            body: "Even the file names are locked.".into(),
            wrong: None,
            several: false,
        };
        let state = archive(Stage::Opening {
            slow: true,
            to: to("a"),
            password: Some(password.clone()),
        });
        expect(&state, "", "", "");
        assert_eq!(sheet(&state).map(|s| s.kind), Some(SheetKind::Password));

        let running = job(Phase::Going, Some(JobQuestion::Password(password)));
        expect(
            &running,
            "412 of 1,284 files, about 20 seconds left",
            "Cancel",
            "",
        );

        let clash = ClashQuestion::All {
            files: 12,
            others: 1272,
            folder: "Iceland trip".into(),
            example: "Budget (1).xlsx".into(),
        };
        let before = archive(Stage::Browsing {
            listing: zip(),
            to: to("Iceland trip"),
            selected: None,
            question: Some(Preflight::Clash(clash.clone())),
            drag: None,
        });
        expect(&before, "ZIP, 1,284 files, 3.2 GB unpacked", "", "");
        let asked = sheet(&before).expect("a sheet");
        assert_eq!(asked.heading, "12 files are already in Iceland trip");
        assert_eq!(
            asked.body,
            "Your answer applies to all of them. The other 1,272 files aren’t affected."
        );
        assert_eq!(asked.cancel, "Cancel");

        let during = job(Phase::Going, Some(JobQuestion::Clash(clash)));
        expect(&during, "Waiting for your answer", "Cancel", "");
        assert_eq!(sheet(&during).expect("a sheet").cancel, "");
    }

    #[test]
    fn pages_say_why_nothing_opened() {
        let state = archive(Stage::CantOpen(Page {
            heading: "This archive is damaged".into(),
            body: "b".into(),
            hint: "h".into(),
        }));
        expect(&state, "Can’t be opened", "Open another…", "");
        assert!(label(&state).primary_quiet);
        assert_eq!(
            page(&state).expect("a page").heading,
            "This archive is damaged"
        );

        let missing = archive(Stage::MissingPart {
            part: Some(3),
            file: "backup.part3.rar".into(),
        });
        expect(&missing, "Part 3 is missing", "Try again", "");
        assert_eq!(
            page(&missing).expect("a page").body,
            "Put backup.part3.rar in the same folder as the others, then try again."
        );
    }

    #[test]
    fn damaged_part_way_and_limit_while_listing() {
        let damaged = Listing {
            files: 812,
            problem: Some(ListProblem::Damaged),
            ..zip()
        };
        expect(
            &browsing(damaged, None),
            "Damaged after 812 files. Those can still be extracted.",
            "Extract 812 files",
            "",
        );
        let limit = Listing {
            files: 1,
            problem: Some(ListProblem::Limit),
            ..zip()
        };
        expect(
            &browsing(limit, None),
            "Stopped reading after 1 file. This unpacks to far more than expected.",
            "Extract all",
            "",
        );
    }

    #[test]
    fn unsafe_entries() {
        let listing = Listing {
            files: 7,
            unpacked: Some(4_100_000),
            unsafe_items: 2,
            ..zip()
        };
        expect(
            &browsing(listing, None),
            "ZIP, 9 files, 4.1 MB unpacked. 2 unsafe items won’t be extracted.",
            "Extract 7 files",
            "",
        );
    }

    #[test]
    fn limit_reached_and_not_enough_space() {
        let state = archive(Stage::Limit {
            done: 3,
            created: true,
            question: LimitQuestion::Output {
                input: 42_000,
                output: 1_000_000_000,
                ahead: false,
            },
            to: to("invoice"),
        });
        expect(&state, "Stopped after 3 files", "", "");
        let asked = sheet(&state).expect("a sheet");
        assert_eq!(
            asked.heading,
            "Stopped: this unpacks to far more than expected"
        );
        assert_eq!(
            (asked.confirm.as_str(), asked.other.as_str()),
            ("Delete the files", "Continue anyway")
        );

        let space = archive(Stage::Browsing {
            listing: zip(),
            to: to("Iceland trip"),
            selected: None,
            question: Some(Preflight::LowSpace {
                disk: "Data (D:)".into(),
                needed: 3_200_000_000,
                free: 1_100_000_000,
            }),
            drag: None,
        });
        expect(&space, "ZIP, 1,284 files, 3.2 GB unpacked", "", "");
        let asked = sheet(&space).expect("a sheet");
        assert_eq!(asked.heading, "Not enough space on Data (D:)");
        assert_eq!(
            asked.body,
            "These files need 3.2 GB and there is 1.1 GB free."
        );
    }

    #[test]
    fn disk_full_and_removed() {
        let state = archive(Stage::DiskFull {
            disk: "Data (D:)".into(),
            done: 806,
            total: Some(1284),
            progress: Some(0.63),
            created: true,
            to: to("Iceland trip"),
        });
        expect(
            &state,
            "Stopped: Data (D:) is full. 806 of 1,284 files extracted.",
            "Try again",
            "Delete those files",
        );
        expect(
            &archive(Stage::Removed),
            "This archive has been moved or deleted",
            "Open another…",
            "",
        );
    }

    #[test]
    fn several_archives() {
        let batch = |stage| WindowState::Batch { archives: 4, stage };
        let ready = batch(BatchStage::Ready {
            files: 4102,
            unpacked: Some(5_900_000_000),
            to: None,
            question: None,
        });
        expect(&ready, "4,102 files, 5.9 GB unpacked", "Extract all", "");
        assert_eq!(label(&ready).title_stem, "4 archives");
        assert_eq!(label(&ready).dest_parent, "The folder each archive is in");
        let done = batch(BatchStage::Done {
            extracted: 3,
            total: 4,
            problems: 1,
            to: None,
        });
        expect(
            &done,
            "Extracted 3 of 4 archives. 1 has problems.",
            &s::show_in_explorer(),
            "",
        );
    }

    #[test]
    fn what_a_drag_says_takes_the_place_of_the_facts() {
        for (note, facts) in [
            (DragNote::Getting(2), "Getting 2 items ready to drag…"),
            (DragNote::Getting(1), "Getting 1 item ready to drag…"),
            (DragNote::Ready, "Ready. Drag again, or press Extract."),
            (
                DragNote::TooLarge,
                "Too large to drag. Press Extract instead.",
            ),
            (
                DragNote::Failed,
                "Couldn’t get that ready to drag. Press Extract instead.",
            ),
        ] {
            let state = archive(Stage::Browsing {
                listing: zip(),
                to: to("Iceland trip"),
                selected: None,
                question: None,
                drag: Some(note),
            });
            expect(&state, facts, "Extract all", "");
        }
    }
}
