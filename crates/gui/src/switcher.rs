//! The tick boxes of Settings: the system's entries are changed off the UI thread, one change at a time and in the
//! order they were asked for.

use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use crate::integrate::{Integration, Switch};
use crate::work::{Message, Outbox};

struct Change {
    switch: Switch,
    on: bool,
    /// The window that asked, which is told how it went.
    asked: Outbox,
}

/// Dropping it waits for the changes in hand, so that the program does not end half way through one.
pub(crate) struct Switcher {
    pub entries: Arc<dyn Integration>,
    changes: Option<Sender<Change>>,
    thread: Option<JoinHandle<()>>,
}

impl Switcher {
    pub fn new(entries: Arc<dyn Integration>) -> Self {
        let (changes, asked) = channel::<Change>();
        let worker = entries.clone();
        let thread = std::thread::Builder::new()
            .name("switches".to_owned())
            .spawn(move || {
                for change in asked {
                    let done = worker.set(change.switch, change.on);
                    change.asked.send(Message::Switched(done));
                }
            })
            .ok();
        Self {
            entries,
            changes: Some(changes),
            thread,
        }
    }

    pub fn change(&self, switch: Switch, on: bool, asked: Outbox) {
        let change = Change { switch, on, asked };
        // Without a thread the change is made here: late is better than never.
        match (&self.thread, &self.changes) {
            (Some(_), Some(changes)) => {
                let _ = changes.send(change);
            }
            _ => {
                let done = self.entries.set(change.switch, change.on);
                change.asked.send(Message::Switched(done));
            }
        }
    }
}

impl Drop for Switcher {
    fn drop(&mut self) {
        self.changes = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
