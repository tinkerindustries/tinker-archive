//! Running a program and asking the system what it cost, and what else the
//! machine was doing meanwhile.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// One program and its arguments.
pub struct Invocation {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

/// What one run cost. A pipeline counts as one: the times and memory of its
/// programs are added.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cost {
    pub wall: f64,
    /// User and system time of the programs, in seconds.
    pub cpu: f64,
    /// Peak resident memory, in bytes.
    pub peak: u64,
    /// Most threads seen, when they were sampled.
    pub threads: Option<u32>,
    pub success: bool,
}

/// Runs the programs, each one's output going into the next. With `sample`, a
/// thread watches how many threads they have, which costs some time itself:
/// use it on runs that are not timed.
pub fn run(pipeline: &[Invocation], errors: &Path, sample: bool) -> io::Result<Cost> {
    let errors = File::create(errors)?;
    let mut children: Vec<Child> = Vec::with_capacity(pipeline.len());
    let started = Instant::now();
    for (i, step) in pipeline.iter().enumerate() {
        let input = match children.last_mut().and_then(|c| c.stdout.take()) {
            Some(output) => Stdio::from(output),
            None => Stdio::null(),
        };
        let output = if i + 1 < pipeline.len() {
            Stdio::piped()
        } else {
            Stdio::null()
        };
        let child = Command::new(&step.program)
            .args(&step.args)
            .stdin(input)
            .stdout(output)
            .stderr(errors.try_clone()?)
            .spawn()?;
        children.push(child);
    }

    let pids: Vec<u32> = children.iter().map(Child::id).collect();
    let stop = AtomicBool::new(false);
    let mut cost = Cost {
        success: true,
        ..Cost::default()
    };
    let threads = std::thread::scope(|scope| -> io::Result<Option<u32>> {
        let sampler = sample.then(|| {
            scope.spawn(|| {
                let mut most = vec![0; pids.len()];
                while !stop.load(Ordering::Relaxed) {
                    for (most, &pid) in most.iter_mut().zip(&pids) {
                        *most = (*most).max(system::threads(pid).unwrap_or(0));
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                most.iter().sum::<u32>()
            })
        });
        let waited: io::Result<()> = children.iter_mut().try_for_each(|child| {
            let one = system::wait(child)?;
            cost.cpu += one.cpu;
            cost.peak += one.peak;
            cost.success &= one.success;
            Ok(())
        });
        cost.wall = started.elapsed().as_secs_f64();
        stop.store(true, Ordering::Relaxed);
        waited?;
        Ok(sampler
            .and_then(|sampler| sampler.join().ok())
            .filter(|&n| n > 0))
    })?;
    cost.threads = threads;
    Ok(cost)
}

/// Processor seconds the whole machine has used since some fixed moment.
pub fn machine_busy() -> Option<f64> {
    system::busy()
}

/// Processor seconds this program has used.
pub fn own_cpu() -> f64 {
    system::own_cpu()
}

/// Asks the system to write what it is holding, so that the output of one run
/// is not being written out during the next. Windows has no such call for an
/// ordinary user.
pub fn flush() {
    system::flush();
}

struct Ended {
    cpu: f64,
    peak: u64,
    success: bool,
}

#[cfg(windows)]
mod system {
    // The standard library does not say what a program cost.
    #![allow(unsafe_code)]

    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessTimes, GetSystemTimes,
    };

    use super::Ended;

    fn seconds(time: FILETIME) -> f64 {
        let ticks = u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
        ticks as f64 * 1e-7
    }

    const NO_TIME: FILETIME = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };

    fn process_cpu(process: HANDLE) -> io::Result<f64> {
        let (mut created, mut exited, mut kernel, mut user) = (NO_TIME, NO_TIME, NO_TIME, NO_TIME);
        // SAFETY: `process` is a process handle that is open, and each pointer
        // is to a FILETIME that lives through the call.
        let ok =
            unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(seconds(kernel) + seconds(user))
    }

    pub(super) fn wait(child: &mut Child) -> io::Result<Ended> {
        let status = child.wait()?;
        let process = child.as_raw_handle() as HANDLE;
        let cpu = process_cpu(process)?;
        // SAFETY: a struct of integers, for which zero is a valid value.
        let mut memory: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: the handle stays open while `child` lives, and `size` is the
        // size of what the pointer is to.
        let ok = unsafe { K32GetProcessMemoryInfo(process, &mut memory, size) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Ended {
            cpu,
            peak: memory.PeakWorkingSetSize as u64,
            success: status.success(),
        })
    }

    pub(super) fn threads(pid: u32) -> Option<u32> {
        // SAFETY: no pointers are passed.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        // SAFETY: a struct of integers and an array of them.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        // SAFETY: the snapshot is open and `entry` has its size set.
        let mut more = unsafe { Process32FirstW(snapshot, &mut entry) };
        while more != 0 {
            if entry.th32ProcessID == pid {
                found = Some(entry.cntThreads);
                break;
            }
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot, &mut entry) };
        }
        // SAFETY: the snapshot is open and not used again.
        unsafe { CloseHandle(snapshot) };
        found
    }

    pub(super) fn busy() -> Option<f64> {
        let (mut idle, mut kernel, mut user) = (NO_TIME, NO_TIME, NO_TIME);
        // SAFETY: each pointer is to a FILETIME that lives through the call.
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        // The kernel's time includes the idle time.
        (ok != 0).then(|| seconds(kernel) + seconds(user) - seconds(idle))
    }

    pub(super) fn own_cpu() -> f64 {
        // SAFETY: takes nothing, and returns a handle that needs no closing.
        process_cpu(unsafe { GetCurrentProcess() }).unwrap_or(0.0)
    }

    pub(super) fn flush() {}
}

#[cfg(unix)]
mod system {
    // The standard library does not say what a program cost.
    #![allow(unsafe_code)]

    use std::io;
    use std::process::Child;

    use super::Ended;

    fn seconds(time: libc::timeval) -> f64 {
        time.tv_sec as f64 + time.tv_usec as f64 * 1e-6
    }

    /// `ru_maxrss` is in bytes on macOS and in KiB elsewhere.
    const RSS_UNIT: u64 = if cfg!(target_os = "macos") { 1 } else { 1024 };

    pub(super) fn wait(child: &mut Child) -> io::Result<Ended> {
        let pid = child.id() as libc::pid_t;
        let mut status = 0;
        // SAFETY: a struct of integers, for which zero is a valid value.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // `Child::wait` gives no resource usage, so the child is reaped here.
        // `child` is not waited for again.
        loop {
            // SAFETY: both pointers are to values that live through the call.
            let waited = unsafe { libc::wait4(pid, &mut status, 0, &mut usage) };
            if waited == pid {
                break;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(Ended {
            cpu: seconds(usage.ru_utime) + seconds(usage.ru_stime),
            peak: usage.ru_maxrss.max(0) as u64 * RSS_UNIT,
            success: libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn threads(pid: u32) -> Option<u32> {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        status
            .lines()
            .find_map(|line| line.strip_prefix("Threads:"))
            .and_then(|n| n.trim().parse().ok())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn threads(pid: u32) -> Option<u32> {
        // SAFETY: a struct of integers, for which zero is a valid value.
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = size_of::<libc::proc_taskinfo>() as libc::c_int;
        let out = std::ptr::from_mut(&mut info).cast();
        // SAFETY: `size` is the size of what `out` points to.
        let got =
            unsafe { libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTASKINFO, 0, out, size) };
        (got == size).then(|| info.pti_threadnum.max(0) as u32)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn threads(_pid: u32) -> Option<u32> {
        None
    }

    #[cfg(target_os = "linux")]
    pub(super) fn busy() -> Option<f64> {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        let line = stat.lines().next()?.strip_prefix("cpu ")?;
        let ticks: Vec<u64> = line
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        // user, nice, system, idle, iowait, irq, softirq, steal; guest time is
        // already in user.
        let busy: u64 = ticks
            .iter()
            .enumerate()
            .filter(|&(i, _)| i < 8 && i != 3 && i != 4)
            .map(|(_, &n)| n)
            .sum();
        // SAFETY: takes a number and returns one.
        let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        (per_second > 0).then(|| busy as f64 / per_second as f64)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn busy() -> Option<f64> {
        // SAFETY: a struct of integers, for which zero is a valid value.
        let mut load: libc::host_cpu_load_info = unsafe { std::mem::zeroed() };
        let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
        // SAFETY: `count` says how many integers `load` holds. libc marks
        // `mach_host_self` as better had from another crate, which is not
        // worth a dependency in a harness.
        #[allow(deprecated)]
        let result = unsafe {
            libc::host_statistics(
                libc::mach_host_self(),
                libc::HOST_CPU_LOAD_INFO,
                std::ptr::from_mut(&mut load).cast(),
                &mut count,
            )
        };
        // SAFETY: takes a number and returns one.
        let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        // user, system, idle, nice
        let ticks = load.cpu_ticks;
        let busy = u64::from(ticks[0]) + u64::from(ticks[1]) + u64::from(ticks[3]);
        (result == 0 && per_second > 0).then(|| busy as f64 / per_second as f64)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn busy() -> Option<f64> {
        None
    }

    pub(super) fn own_cpu() -> f64 {
        // SAFETY: a struct of integers, for which zero is a valid value.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: the pointer is to a value that lives through the call.
        let result = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        if result != 0 {
            return 0.0;
        }
        seconds(usage.ru_utime) + seconds(usage.ru_stime)
    }

    pub(super) fn flush() {
        // SAFETY: takes and returns nothing.
        unsafe { libc::sync() };
    }
}
