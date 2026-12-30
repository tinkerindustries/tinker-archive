//! What programs send each other goes through pipes. Neither end may hold up the other, and what comes has a limit.

use std::fs::File;
use std::io::{self, PipeReader, Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// Waits until one of `on` is ready, or for `most`.
pub fn wait(on: &mut [PollFd<'_>], most: Option<Duration>) -> io::Result<()> {
    let time = most.map(|most| Timespec {
        tv_sec: most.as_secs().cast_signed(),
        tv_nsec: most.subsec_nanos().into(),
    });
    match poll(on, time.as_ref()) {
        Ok(_) | Err(rustix::io::Errno::INTR) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Bytes on their way from another program.
pub struct Arrival {
    pub pipe: PipeReader,
    pub bytes: Vec<u8>,
    most: usize,
}

impl Arrival {
    /// `ask` is given the end that the other program writes to.
    pub fn new(most: usize, ask: impl FnOnce(BorrowedFd<'_>)) -> Option<Self> {
        let (pipe, theirs) = io::pipe().ok()?;
        rustix::io::ioctl_fionbio(&pipe, true).ok()?;
        ask(theirs.as_fd());
        Some(Self {
            pipe,
            bytes: Vec::new(),
            most,
        })
    }

    /// Takes what is there. `true` once that was all. What is too long or breaks off counts as nothing.
    pub fn read(&mut self) -> bool {
        let mut buffer = [0; 1 << 14];
        loop {
            match self.pipe.read(&mut buffer) {
                Ok(0) => return true,
                Ok(count) if self.bytes.len() + count <= self.most => {
                    self.bytes.extend_from_slice(&buffer[..count]);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return false,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Ok(_) | Err(_) => {
                    self.bytes.clear();
                    return true;
                }
            }
        }
    }

    /// Waits for more. `false` after `until`.
    pub fn wait(&self, until: Instant) -> bool {
        let left = until.saturating_duration_since(Instant::now());
        !left.is_zero() && wait(&mut [PollFd::new(&self.pipe, PollFlags::IN)], Some(left)).is_ok()
    }
}

/// Bytes on their way to another program.
pub struct Giving {
    pub pipe: File,
    bytes: Arc<[u8]>,
    sent: usize,
}

impl Giving {
    pub fn new(pipe: OwnedFd, bytes: Arc<[u8]>) -> Option<Self> {
        rustix::io::ioctl_fionbio(&pipe, true).ok()?;
        Some(Self {
            pipe: pipe.into(),
            bytes,
            sent: 0,
        })
    }

    /// Writes what fits. `true` once there is no more to do.
    pub fn write(&mut self) -> bool {
        while self.sent < self.bytes.len() {
            match self.pipe.write(&self.bytes[self.sent..]) {
                Ok(count) if count > 0 => self.sent += count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return false,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                _ => return true,
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrival(most: usize) -> (Arrival, OwnedFd) {
        let mut theirs = None;
        let arrival = Arrival::new(most, |fd| theirs = fd.try_clone_to_owned().ok()).unwrap();
        (arrival, theirs.unwrap())
    }

    #[test]
    fn a_long_list_goes_through_in_pieces() {
        let bytes: Arc<[u8]> = (0..1 << 20).map(|n: u32| n as u8).collect();
        let (mut arrival, theirs) = arrival(bytes.len());
        assert!(!arrival.read(), "nothing yet");
        let mut giving = Some(Giving::new(theirs, bytes.clone()).unwrap());
        assert!(
            !giving.as_mut().unwrap().write(),
            "more than a pipe holds, and nothing waits"
        );
        while !arrival.read() {
            giving.take_if(Giving::write);
        }
        assert!(arrival.bytes == *bytes);
    }

    #[test]
    fn too_much_is_nothing() {
        let (mut arrival, theirs) = arrival(10);
        assert!(Giving::new(theirs, Arc::from([1; 11])).unwrap().write());
        assert!(arrival.read());
        assert!(arrival.bytes.is_empty());
    }

    #[test]
    fn a_reader_that_went_away_ends_the_giving() {
        let (arrival, theirs) = arrival(10);
        drop(arrival);
        assert!(
            Giving::new(theirs, vec![1; 1 << 20].into())
                .unwrap()
                .write()
        );
    }

    #[test]
    fn a_program_that_sends_nothing_is_not_waited_for() {
        let (arrival, _theirs) = arrival(10);
        let start = Instant::now();
        assert!(arrival.wait(start + Duration::from_millis(30)));
        while arrival.wait(start + Duration::from_millis(30)) {}
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
