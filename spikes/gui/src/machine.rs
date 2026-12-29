//! What a measurement was taken on, and the statistics printed for it.

/// Median, minimum, maximum and the 99th percentile of `values`.
pub struct Stats {
    pub median: f64,
    pub min: f64,
    pub max: f64,
    pub p99: f64,
}

pub fn stats(values: &[f64]) -> Stats {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n == 0 {
        return Stats {
            median: f64::NAN,
            min: f64::NAN,
            max: f64::NAN,
            p99: f64::NAN,
        };
    }
    let median = if n.is_multiple_of(2) {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    } else {
        v[n / 2]
    };
    let p99 = v[((n as f64 * 0.99).ceil() as usize).clamp(1, n) - 1];
    Stats {
        median,
        min: v[0],
        max: v[n - 1],
        p99,
    }
}

/// Prints how busy the machine was once a measurement had finished.
pub fn describe_after() {
    #[cfg(windows)]
    println!(
        "MACHINE     CPU busy after the run: {:.0}%",
        crate::win::cpu_load()
    );
    #[cfg(unix)]
    println!(
        "MACHINE     after the run: {}",
        std::process::Command::new("uptime")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    );
}

/// Prints the machine, what else is running, and whether the screen is real.
pub fn describe() {
    println!(
        "MACHINE     {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    #[cfg(windows)]
    {
        println!("MACHINE     {}", crate::win::cpu_and_os());
        println!("MACHINE     {}", crate::win::session_note());
        println!(
            "MACHINE     CPU busy before the run: {:.0}%",
            crate::win::cpu_load()
        );
    }
    #[cfg(unix)]
    {
        let run = |cmd: &str, args: &[&str]| {
            std::process::Command::new(cmd)
                .args(args)
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default()
        };
        println!("MACHINE     {}", run("uname", &["-srm"]));
        if cfg!(target_os = "macos") {
            println!(
                "MACHINE     {}",
                run("sysctl", &["-n", "machdep.cpu.brand_string"])
            );
        } else if let Ok(info) = std::fs::read_to_string("/proc/cpuinfo")
            && let Some(line) = info.lines().find(|l| l.starts_with("model name"))
        {
            println!(
                "MACHINE     {}",
                line.split(':').nth(1).unwrap_or("").trim()
            );
        }
        println!("MACHINE     load: {}", run("uptime", &[]));
    }
}
