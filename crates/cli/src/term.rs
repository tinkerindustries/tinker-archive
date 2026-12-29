//! What the operating system knows about the terminal.

use std::fs::File;
use std::io::{self, IsTerminal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

pub fn is_terminal(stream: Stream) -> bool {
    match stream {
        Stream::Out => io::stdout().is_terminal(),
        Stream::Err => io::stderr().is_terminal(),
    }
}

/// The standard output as a plain file, which takes any bytes, even to a
/// Windows console.
pub fn raw_stdout() -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        Ok(File::from(io::stdout().as_fd().try_clone_to_owned()?))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        Ok(File::from(io::stdout().as_handle().try_clone_to_owned()?))
    }
}

#[cfg(windows)]
mod system {
    #![allow(unsafe_code)]

    use std::sync::Mutex;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
        STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode,
    };

    use super::Stream;

    /// The input mode to put back after a password.
    static SAVED: Mutex<Option<u32>> = Mutex::new(None);

    fn mode(which: STD_HANDLE) -> Option<(HANDLE, u32)> {
        // SAFETY: GetStdHandle has no preconditions. GetConsoleMode writes one
        // u32 to a valid pointer and fails on a handle that is not a console.
        unsafe {
            let handle = GetStdHandle(which);
            let mut mode = 0;
            (GetConsoleMode(handle, &mut mode) != 0).then_some((handle, mode))
        }
    }

    fn set(handle: HANDLE, mode: u32) -> bool {
        // SAFETY: a console handle from `mode` above; the call takes no memory.
        unsafe { SetConsoleMode(handle, mode) != 0 }
    }

    fn output(stream: Stream) -> STD_HANDLE {
        match stream {
            Stream::Out => STD_OUTPUT_HANDLE,
            Stream::Err => STD_ERROR_HANDLE,
        }
    }

    /// Whether questions can be asked: a real console, not a pipe that poses as
    /// a terminal, as some Git Bash windows give.
    pub fn can_ask() -> (bool, bool) {
        (
            mode(STD_INPUT_HANDLE).is_some(),
            mode(STD_ERROR_HANDLE).is_some(),
        )
    }

    /// Turns on escape sequences. False if the console will not have them.
    pub fn enable_color(stream: Stream) -> bool {
        match mode(output(stream)) {
            Some((handle, mode)) => set(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING),
            // Not a console: whatever reads it understands them or was asked to.
            None => true,
        }
    }

    /// Columns of the console that stderr goes to.
    pub fn width() -> Option<usize> {
        // SAFETY: the structure is plain data that the call fills in, and the
        // call fails on a handle that is not a console.
        let info = unsafe {
            let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
            let handle = GetStdHandle(STD_ERROR_HANDLE);
            (GetConsoleScreenBufferInfo(handle, &mut info) != 0).then_some(info)
        }?;
        usize::try_from(i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1).ok()
    }

    pub fn hide_echo() {
        if let Some((handle, mode)) = mode(STD_INPUT_HANDLE) {
            *SAVED.lock().unwrap_or_else(|p| p.into_inner()) = Some(mode);
            set(handle, mode & !ENABLE_ECHO_INPUT);
        }
    }

    /// Puts echo back, if it was taken away.
    pub fn restore_echo() {
        let saved = SAVED.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let (Some(saved), Some((handle, _))) = (saved, mode(STD_INPUT_HANDLE)) {
            set(handle, saved);
        }
    }

    /// Without echo the console does not move on when Enter is pressed.
    pub const ENTER_IS_SILENT: bool = true;
}

#[cfg(unix)]
mod system {
    #![allow(unsafe_code)]

    use std::io::{self, IsTerminal};
    use std::sync::Mutex;

    use super::Stream;

    /// The terminal settings to put back after a password.
    static SAVED: Mutex<Option<libc::termios>> = Mutex::new(None);

    pub fn can_ask() -> (bool, bool) {
        (io::stdin().is_terminal(), io::stderr().is_terminal())
    }

    pub fn enable_color(_: Stream) -> bool {
        true
    }

    pub fn width() -> Option<usize> {
        // SAFETY: the call writes one winsize, which is plain data, and fails
        // on a descriptor that is not a terminal.
        let size = unsafe {
            let mut size: libc::winsize = std::mem::zeroed();
            let request = libc::TIOCGWINSZ as _;
            (libc::ioctl(libc::STDERR_FILENO, request, &mut size) == 0).then_some(size)
        }?;
        (size.ws_col > 0).then_some(usize::from(size.ws_col))
    }

    pub fn hide_echo() {
        // SAFETY: tcgetattr fills the plain structure, which is read only if it
        // succeeded; tcsetattr reads it.
        unsafe {
            let mut settings: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut settings) != 0 {
                return;
            }
            *SAVED.lock().unwrap_or_else(|p| p.into_inner()) = Some(settings);
            settings.c_lflag &= !libc::ECHO;
            settings.c_lflag |= libc::ECHONL;
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &settings);
        }
    }

    pub fn restore_echo() {
        let saved = SAVED.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(saved) = saved {
            // SAFETY: a structure that tcgetattr filled.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &saved) };
        }
    }

    pub const ENTER_IS_SILENT: bool = false;
}

pub use system::{ENTER_IS_SILENT, can_ask, enable_color, hide_echo, restore_echo, width};
