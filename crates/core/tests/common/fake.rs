//! An archive made of entries given in full, for what tar cannot say:
//! attributes and passwords.

use std::ops::ControlFlow;
use std::path::Path;
use std::time::SystemTime;

use tinker_archive_core as engine;

use engine::{
    Archive, Entry, EntryKind, EntryPath, Format, JobContext, Rejection, Result, Selection, Sink,
    Trial,
};

#[derive(Default)]
pub struct Fake {
    entries: Vec<(Entry, Vec<u8>)>,
    /// Asked for before anything is extracted.
    pub password: Option<&'static str>,
}

impl Fake {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn entry(
        mut self,
        path: &str,
        kind: EntryKind,
        data: &str,
        change: impl FnOnce(&mut Entry),
    ) -> Self {
        let index = self.entries.len() as u64;
        let mut entry = Entry::new(index, EntryPath::from(path), kind);
        entry.size = Some(data.len() as u64);
        entry.modified = Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1 << 30));
        change(&mut entry);
        self.entries.push((entry, data.as_bytes().to_vec()));
        self
    }

    pub fn file(self, path: &str, data: &str) -> Self {
        self.entry(path, EntryKind::File, data, |_| {})
    }
}

impl Archive for Fake {
    fn format(&self) -> Format {
        Format::Zip
    }

    fn path(&self) -> Option<&Path> {
        None
    }

    fn input_size(&self) -> Option<u64> {
        None
    }

    fn lists_cheaply(&self) -> bool {
        true
    }

    fn list(
        &mut self,
        _: &JobContext,
        visit: &mut dyn FnMut(&Entry) -> ControlFlow<()>,
    ) -> Result<()> {
        for (entry, _) in &self.entries {
            if visit(entry).is_break() {
                break;
            }
        }
        Ok(())
    }

    fn extract(&mut self, job: &JobContext, selection: &Selection, sink: &Sink) -> Result<()> {
        job.progress().start(0);
        if let Some(password) = self.password {
            job.unlock(Path::new("fake"), None, |tried| {
                Ok(if tried.expose() == password {
                    Trial::Opened(())
                } else {
                    Trial::Rejected(Rejection::Wrong)
                })
            })?;
        }
        for (entry, data) in &self.entries {
            if !selection.contains(entry) {
                sink.pass_over()?;
                continue;
            }
            if let Some(ticket) = sink.claim(entry)? {
                let mut writer = sink.open(ticket)?;
                writer.write_chunk(data)?;
                writer.finish()?;
            }
        }
        Ok(())
    }
}
