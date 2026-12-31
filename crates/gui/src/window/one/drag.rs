//! Dragging rows out: what is dragged is first extracted to a folder of the window's own, through the same sink as any
//! extraction, and the system then carries the files from there (docs/design/gui.md, section 8).

use tinker_archive_core::{Error, ErrorKind};

use super::*;
use crate::dragout::{DragEnd, Staging};
use crate::text::count;

/// Above this unpacked, or without knowing, nothing is staged.
const MOST: u64 = 1_000_000_000;
/// Staging that takes longer than this says so.
const SOON: Duration = Duration::from_millis(150);

#[derive(Default)]
pub(super) struct Dragging {
    staging: Option<Staging>,
    staged: Option<Staged>,
    /// Requests the engine has not answered. What it says until then is about them: it answers in order.
    pub pending: u32,
    /// The button that started the drag is still down.
    held: bool,
    pub note: Option<DragNote>,
}

struct Staged {
    entries: BTreeSet<u64>,
    folder: PathBuf,
    /// What the picture under the pointer says, and whether it shows a folder.
    name: String,
    is_folder: bool,
    items: u64,
    cancel: CancelToken,
    /// `None` while the engine is at it.
    files: Option<Vec<PathBuf>>,
    /// The extraction this stands in for, to say what went wrong.
    spec: Box<Spec>,
}

impl Dragging {
    /// Nothing is wanted any more of what the engine may still be doing.
    pub fn given_up(&self) -> bool {
        self.staged
            .as_ref()
            .is_none_or(|staged| staged.cancel.is_cancelled())
    }

    /// Stops what is being staged. What has been staged is kept.
    pub fn give_up(&mut self) {
        if let Some(staged) = &self.staged
            && staged.files.is_none()
        {
            staged.cancel.cancel();
        }
        self.note = None;
    }
}

impl One {
    /// Rows have been dragged: the selection is what is dragged.
    pub fn drag(&mut self, shell: &mut Shell) {
        if self.source.open_error.is_some()
            || self.source.gone
            || self.removing
            || self.waiting.is_some()
            || !matches!(self.job, Job::Idle | Job::Ended(_))
        {
            return;
        }
        self.job = Job::Idle;
        self.selection = shell.model.selection();
        if self.selection.top.is_empty() {
            return;
        }
        if self.unpacked(shell).is_none_or(|unpacked| unpacked > MOST) {
            self.drag.note = Some(DragNote::TooLarge);
            return;
        }
        self.drag.held = true;
        if let Some(staged) = &self.drag.staged
            && staged.entries == self.selection.entries
            && !staged.cancel.is_cancelled()
        {
            if staged.files.is_some() {
                self.begin_drag(shell);
            }
            return;
        }
        self.stage_selection(shell);
    }

    /// What the selection unpacks to, if the whole list says.
    fn unpacked(&self, shell: &Shell) -> Option<u64> {
        if !self.listed(shell) || !matches!(self.source.listed, Some(Ok(()))) {
            return None;
        }
        let tree = shell.model.tree();
        if !tree.unpacked_known {
            return None;
        }
        self.selection
            .top
            .iter()
            .filter_map(|&id| tree.nodes.get(id as usize))
            .try_fold(0u64, |sum, node| {
                let size = if node.kind == Kind::Folder {
                    Some(node.total)
                } else if node.kind == Kind::Link {
                    Some(0)
                } else {
                    node.size
                };
                Some(sum.saturating_add(size?))
            })
    }

    fn stage_selection(&mut self, shell: &mut Shell) {
        self.drag.give_up();
        self.drag.staged = None;
        if self.drag.staging.is_none() {
            self.drag.staging = Staging::new(&shell.app.config.temporary).ok();
        }
        let folder = self.drag.staging.as_ref().and_then(|s| s.next().ok());
        let Some(folder) = folder else {
            self.drag.note = Some(DragNote::Failed);
            return;
        };
        let tree = shell.model.tree();
        let items = self.selection.top.len() as u64;
        let one = match self.selection.top.as_slice() {
            [id] => tree.nodes.get(*id as usize),
            _ => None,
        };
        let name = one.map_or_else(|| count(items, "item"), |node| clean(&node.name).0);
        let is_folder = one.is_some_and(|node| node.kind == Kind::Folder);

        let base = self.base_folder(shell);
        let spec = self.spec(shell, false, base);
        let cancel = CancelToken::new();
        let mut request = spec.request(cancel.clone());
        request.destination = Destination::Folder(folder.clone());
        request.journal = Journal::new();
        // The folder is empty: only the archive itself can have two of a name.
        request.existing = Existing::Answered(Resolution::Rename);
        request.checks = Checks {
            space: false,
            clashes: false,
        };
        self.source.engine.extract(request);
        self.drag.pending += 1;
        self.drag.staged = Some(Staged {
            entries: self.selection.entries.clone(),
            folder: folder.clone(),
            name,
            is_folder,
            items,
            cancel,
            files: None,
            spec,
        });
        shell.after(SOON, move |controller| controller.staging_is_slow(&folder));
    }

    /// Staging `folder` has taken long enough to be worth saying.
    pub fn staging_is_slow(&mut self, folder: &std::path::Path) {
        if let Some(staged) = &self.drag.staged
            && staged.folder == folder
            && staged.files.is_none()
            && !staged.cancel.is_cancelled()
        {
            self.drag.note = Some(DragNote::Getting(staged.items));
        }
    }

    /// The engine has answered the oldest request: `None` if it would not start.
    pub(super) fn staged(&mut self, shell: &mut Shell, done: Option<Done>) {
        self.drag.pending = self.drag.pending.saturating_sub(1);
        if self.drag.pending > 0 {
            return;
        }
        let Some(mut staged) = self.drag.staged.take() else {
            return;
        };
        self.drag.note = None;
        if staged.cancel.is_cancelled() {
            return;
        }
        let Some(mut done) = done else {
            self.drag.note = Some(DragNote::Failed);
            return;
        };
        match done.outcome.error.as_ref().map(Error::kind) {
            Some(ErrorKind::Cancelled | ErrorKind::PasswordRequired | ErrorKind::WrongPassword) => {
            }
            // The same states as extracting, whose buttons then act on an extraction.
            Some(_) => {
                done.outcome.report.destination = None;
                self.job = Job::Sent(staged.spec, CancelToken::new());
                self.finished(shell, done);
            }
            None => {
                let mut files: Vec<PathBuf> = std::fs::read_dir(&staged.folder)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|entry| entry.path())
                    .collect();
                files.sort();
                if files.is_empty() || !done.outcome.report.failures.is_empty() {
                    self.drag.note = Some(DragNote::Failed);
                    return;
                }
                staged.files = Some(files);
                self.drag.staged = Some(staged);
                if self.drag.held {
                    self.begin_drag(shell);
                } else {
                    self.drag.note = Some(DragNote::Ready);
                }
            }
        }
    }

    fn begin_drag(&mut self, shell: &mut Shell) {
        let Some(staged) = &self.drag.staged else {
            return;
        };
        let Some(files) = &staged.files else { return };
        self.drag.note = None;
        self.drag.held = false;
        if let Some(staging) = &self.drag.staging {
            staging.out.update(|out| out + 1);
        }
        shell.act(Action::Drag {
            files: files.clone(),
            name: staged.name.clone(),
            folder: staged.is_folder,
        });
    }

    /// The button was let go.
    pub fn released(&mut self) {
        self.drag.held = false;
    }

    pub fn drag_ended(&mut self, end: DragEnd) {
        let Some(staging) = &self.drag.staging else {
            return;
        };
        staging.out.update(|out| out.saturating_sub(1));
        // Anything but a cancel may mean that the files are still being copied from there.
        if end != DragEnd::Cancelled {
            staging.handed.set(true);
        }
    }
}
