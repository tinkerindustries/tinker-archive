//! What the figures were measured on.

use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn output(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !text.is_empty()).then_some(text)
}

#[cfg(windows)]
// The standard library does not say how much memory there is.
#[allow(unsafe_code)]
fn processor_memory_system() -> (Option<String>, Option<u64>, Option<String>) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let key = r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    let processor = output("reg", &["query", key, "/v", "ProcessorNameString"]).and_then(|text| {
        let (_, name) = text.split_once("REG_SZ")?;
        Some(name.trim().to_owned())
    });
    // SAFETY: a struct of integers, for which zero is a valid value.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: the pointer is to a struct with its length set.
    let memory = (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys);
    let system = output("cmd", &["/c", "ver"]);
    (processor, memory, system)
}

#[cfg(target_os = "macos")]
fn processor_memory_system() -> (Option<String>, Option<u64>, Option<String>) {
    let processor = output("sysctl", &["-n", "machdep.cpu.brand_string"]);
    let memory = output("sysctl", &["-n", "hw.memsize"]).and_then(|n| n.parse().ok());
    let system = output("sw_vers", &["-productVersion"]).map(|v| format!("macOS {v}"));
    (processor, memory, system)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn processor_memory_system() -> (Option<String>, Option<u64>, Option<String>) {
    let read = |path: &str| std::fs::read_to_string(path).ok();
    let value = |text: &str, key: &str, after: char| {
        text.lines()
            .find(|line| line.starts_with(key))
            .and_then(|line| line.split_once(after))
            .map(|(_, v)| v.trim().trim_matches('"').to_owned())
    };
    let processor = read("/proc/cpuinfo").and_then(|t| value(&t, "model name", ':'));
    let memory = read("/proc/meminfo")
        .and_then(|t| value(&t, "MemTotal", ':'))
        .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kib| kib * 1024);
    let system = read("/etc/os-release")
        .and_then(|t| value(&t, "PRETTY_NAME", '='))
        .map(|name| match output("uname", &["-r"]) {
            Some(kernel) => format!("{name}, kernel {kernel}"),
            None => name,
        });
    (processor, memory, system)
}

pub struct Machine {
    pub processor: String,
    pub threads: usize,
    pub memory: u64,
    pub system: String,
    /// The commit the harness was built from, if it can be told.
    pub commit: String,
    pub date: String,
}

/// The commit of the checkout the harness is in, marked when changed.
fn commit() -> Option<String> {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let repository = repository.to_str()?;
    let head = output(
        "git",
        &["-C", repository, "rev-parse", "--short=10", "HEAD"],
    )?;
    let changed = output("git", &["-C", repository, "status", "--porcelain"]).is_some();
    Some(if changed {
        format!("{head} with changes")
    } else {
        head
    })
}

/// Year, month and day of a day counted from 1970, by the usual arithmetic on
/// the calendar's 400 year cycle.
fn civil(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

impl Machine {
    pub fn here() -> Self {
        let (processor, memory, system) = processor_memory_system();
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let (year, month, day) = civil(seconds / 86_400);
        Self {
            processor: processor.unwrap_or_else(|| "unknown".into()),
            threads: std::thread::available_parallelism().map_or(1, |n| n.get()),
            memory: memory.unwrap_or(0),
            system: system.unwrap_or_else(|| std::env::consts::OS.into()),
            commit: commit().unwrap_or_else(|| "unknown".into()),
            // In UTC, which may be another day than it is here.
            date: format!(
                "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
                seconds % 86_400 / 3600,
                seconds % 3600 / 60
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_become_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(59), (1970, 3, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(19_675), (2023, 11, 14));
    }
}
