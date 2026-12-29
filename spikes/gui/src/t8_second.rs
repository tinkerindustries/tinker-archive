//! Test 8: a second launch hands its files to the first. `second --selftest` runs real processes
//! against each other; `second window` is the hand test for coming to the front.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use gui_spike::single::{self, Claim, Request, Verb};
use gui_spike::{AppWindow, LabelText, View, report};
use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;

const APP: &str = "tinker-archive-spike";

pub fn main(args: &[String]) {
    match args.first().map(String::as_str) {
        Some("--selftest") => {
            selftest();
            std::process::exit(report::finish());
        }
        Some("--launch") if args.len() >= 3 => launch(&args[1], &args[2], &args[3..]),
        _ => window(
            args.iter()
                .filter(|a| *a != "window")
                .map(PathBuf::from)
                .collect(),
        ),
    }
}

/// One launch without a window, for the self-test. Prints what became of it.
fn launch(name: &str, verb: &str, files: &[String]) {
    let verb = match verb {
        "extract" => Verb::ExtractHere,
        _ => Verb::Open,
    };
    let request = Request {
        verb,
        paths: files.iter().map(PathBuf::from).collect(),
    };
    let claim = single::claim(name, &request, |group| {
        let names: Vec<_> = group
            .paths
            .iter()
            .filter_map(|p| p.file_name()?.to_str())
            .collect();
        println!("GROUP {:?} {}", group.verb, names.join("|"));
    });
    match claim {
        Claim::Forwarded => println!("FORWARDED"),
        Claim::Alone(why) => println!("ALONE {why}"),
        Claim::Primary(primary) => {
            println!("PRIMARY");
            primary.push(request);
            // Commands for the test: `close` asks whether it may exit.
            for line in std::io::stdin().lock().lines() {
                match line.as_deref() {
                    Ok("close") => println!("CLOSE {}", primary.try_close()),
                    _ => break,
                }
            }
        }
    }
}

struct Instance {
    process: Child,
    lines: Receiver<String>,
}

impl Instance {
    fn start(name: &str, verb: &str, files: &[PathBuf]) -> Self {
        let mut process = Command::new(std::env::current_exe().expect("own path"))
            .args(["second", "--launch", name, verb])
            .args(files)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("child process");
        let stdout = BufReader::new(process.stdout.take().expect("stdout"));
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            stdout.lines().map_while(Result::ok).for_each(|l| {
                let _ = tx.send(l);
            });
        });
        Self { process, lines }
    }

    fn line(&self) -> String {
        self.lines
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| "(nothing)".into())
    }

    fn stop(mut self) {
        drop(self.process.stdin.take());
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn file(n: usize) -> PathBuf {
    std::env::temp_dir().join(format!("archive {n} – ü.zip"))
}

/// Sorted file names of a `GROUP` line.
fn names(line: &str) -> Vec<String> {
    let mut names: Vec<String> = line
        .splitn(3, ' ')
        .nth(2)
        .unwrap_or_default()
        .split('|')
        .map(str::to_string)
        .collect();
    names.sort();
    names
}

fn expected(range: std::ops::Range<usize>) -> Vec<String> {
    let mut names: Vec<String> = range.map(|n| format!("archive {n} – ü.zip")).collect();
    names.sort();
    names
}

fn selftest() {
    let name = format!("{APP}-test-{}", std::process::id());

    // Nothing is running yet and five launches race to be first, as for five selected files.
    let cold = format!("{name}-cold");
    let mut all: Vec<Instance> = (0..5)
        .map(|n| Instance::start(&cold, "open", &[file(n)]))
        .collect();
    let answers: Vec<String> = all.iter().map(Instance::line).collect();
    let first = answers.iter().position(|a| a == "PRIMARY");
    let count = |what: &str| answers.iter().filter(|a| *a == what).count();
    report::check(
        count("PRIMARY") == 1 && count("FORWARDED") == 4,
        "with nothing running, one of five launches stays and four hand over",
        format!("{answers:?}"),
    );
    if let Some(first) = first {
        let group = all[first].line();
        report::check(
            names(&group) == expected(0..5),
            "and all five files arrive as one group",
            &group,
        );
    }
    all.drain(..).for_each(Instance::stop);
    let primary = Instance::start(&name, "open", &[file(0)]);
    let first = primary.line();
    report::check(first == "PRIMARY", "the first launch stays", &first);

    // Five launches at once, as Explorer does for five selected files.
    let started = Instant::now();
    let others: Vec<Instance> = (1..6)
        .map(|n| Instance::start(&name, "open", &[file(n)]))
        .collect();
    let answers: Vec<String> = others.iter().map(Instance::line).collect();
    let took = started.elapsed();
    report::check(
        answers.iter().all(|a| a == "FORWARDED"),
        "five launches at once hand over their files and exit",
        format!("{answers:?} after {} ms", took.as_millis()),
    );
    let exits: Vec<bool> = others
        .into_iter()
        .map(|mut i| i.process.wait().is_ok_and(|s| s.success()))
        .collect();
    report::check(
        exits.iter().all(|&e| e),
        "and exit cleanly",
        format!("{exits:?}"),
    );
    let group = primary.line();
    report::check(
        group.starts_with("GROUP Open ") && names(&group) == expected(0..6),
        "all six files, with non-ASCII names intact, arrive as one group",
        &group,
    );

    // 250ms apart is inside the window each time, though the last is 750ms after the first. A busy
    // machine can stretch a gap past 400ms, so the gaps as they happened are what is judged.
    let t0 = Instant::now();
    let mut arrived = Vec::new();
    let mut started = Vec::new();
    for n in 6..10u32 {
        std::thread::sleep(
            (t0 + Duration::from_millis(250) * (n - 6)).saturating_duration_since(Instant::now()),
        );
        let launch = Instance::start(&name, "open", &[file(n as usize)]);
        let _ = launch.line();
        arrived.push(t0.elapsed().as_millis());
        started.push(launch);
    }
    started.into_iter().for_each(|mut i| {
        let _ = i.process.wait();
    });
    let gaps: Vec<u128> = arrived.windows(2).map(|w| w[1] - w[0]).collect();
    let group = primary.line();
    if gaps.iter().all(|&g| g < 390) {
        report::check(
            names(&group) == expected(6..10),
            "launches 250ms apart join, each restarting the 400ms",
            format!("gaps {gaps:?} ms; {group}"),
        );
    } else {
        report::info(
            "launches 250ms apart",
            format!("not judged, this machine stretched a gap: {gaps:?} ms"),
        );
        // Take the groups the split made.
        let mut seen = names(&group).len();
        while seen < 4 {
            seen += names(&primary.line()).len();
        }
    }

    Instance::start(&name, "open", &[file(10)]).stop_when_done();
    std::thread::sleep(Duration::from_millis(700));
    Instance::start(&name, "open", &[file(11)]).stop_when_done();
    let (a, b) = (primary.line(), primary.line());
    report::check(
        names(&a) == expected(10..11) && names(&b) == expected(11..12),
        "launches 700ms apart get their own groups",
        format!("{a} / {b}"),
    );

    Instance::start(&name, "open", &[file(12)]).stop_when_done();
    Instance::start(&name, "extract", &[file(13)]).stop_when_done();
    let mut both = [primary.line(), primary.line()];
    both.sort();
    report::check(
        both[0].starts_with("GROUP ExtractHere") && both[1].starts_with("GROUP Open"),
        "different commands stay apart",
        format!("{both:?}"),
    );

    malformed(&name);
    Instance::start(&name, "open", &[file(14)]).stop_when_done();
    let group = primary.line();
    report::check(
        names(&group) == expected(14..15),
        "after all that, a good launch still works and nothing else was delivered",
        &group,
    );

    match single::security_description(&name) {
        Ok(security) => {
            report::check(
                only_this_user(&security),
                "only this user may open the channel",
                &security,
            );
        }
        Err(e) => report::fail("reading the channel's permissions", e),
    }

    // Closing: once it says yes, newcomers go it alone at once.
    let mut primary = primary;
    let stdin = primary.process.stdin.as_mut().expect("stdin");
    let _ = writeln!(stdin, "close");
    let closing = primary.line();
    let started = Instant::now();
    let late = Instance::start(&name, "open", &[file(15)]);
    let answer = late.line();
    report::check(
        closing == "CLOSE true" && answer.starts_with("ALONE"),
        "a launch during exit opens its own window instead of losing its files",
        format!(
            "{closing}; {answer} after {} ms",
            started.elapsed().as_millis()
        ),
    );
    late.stop();

    // A primary that is killed leaves nothing that stops the next one.
    primary.stop();
    let next = Instance::start(&name, "open", &[file(16)]);
    let first = next.line();
    report::check(
        first == "PRIMARY",
        "after the first is killed, the next launch takes over",
        &first,
    );
    next.stop();

    let hung_name = format!("{name}-hung");
    hung(&hung_name);

    // Every process that used these names has ended.
    for used in [&name, &cold, &hung_name] {
        if let Err(e) = single::remove_leftovers(used) {
            report::fail("removing what the test left behind", e);
        }
    }
}

impl Instance {
    /// Waits for a newcomer to finish.
    fn stop_when_done(mut self) {
        let _ = self.line();
        let _ = self.process.wait();
    }
}

fn only_this_user(security: &str) -> bool {
    if cfg!(windows) {
        // O:<sid>D:P(A;;FA;;;<sid>): one allow entry, for the owner.
        let Some((owner, dacl)) = security.strip_prefix("O:").and_then(|s| s.split_once("D:"))
        else {
            return false;
        };
        dacl.matches('(').count() == 1 && dacl.ends_with(&format!(";;;{owner})"))
    } else {
        security.ends_with("mode 700")
    }
}

/// Sends what a confused or hostile program might.
fn malformed(name: &str) {
    let good = single::encode(&Request {
        verb: Verb::Open,
        paths: vec![file(99)],
    })
    .expect("encode");
    let mut huge = good.clone();
    huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut verb = good.clone();
    verb[8] = 77;
    let mut count = good.clone();
    count[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
    let relative = single::encode(&Request {
        verb: Verb::Open,
        paths: vec!["relative.zip".into()],
    })
    .expect("encode");
    let cases: [(&str, &[u8]); 6] = [
        ("noise", b"GET / HTTP/1.1\r\n\r\n"),
        ("a 4 GB length", &huge),
        ("an unknown command", &verb),
        ("a 4 billion path count", &count),
        ("a relative path", &relative),
        ("half a message", &good[..good.len() / 2]),
    ];
    let mut answered = Vec::new();
    for (what, bytes) in cases {
        if single::send_raw(name, bytes).unwrap_or(false) {
            answered.push(what);
        }
    }
    report::check(
        answered.is_empty(),
        "malformed messages get no answer",
        format!("six kinds sent; answered: {answered:?}"),
    );
    // A good message with no COMMIT must not be acted on.
    let answered = single::send_raw(name, &good);
    report::info(
        "a message whose sender vanishes before COMMIT",
        format!("answered: {answered:?}; it must not show up in the next group"),
    );
}

/// A primary that accepts and never answers, as one that has frozen would.
fn hung(name: &str) {
    let Ok(_silent) = single::listen_silently(name) else {
        report::fail("a frozen first instance", "could not listen");
        return;
    };
    let started = Instant::now();
    let late = Instance::start(name, "open", &[file(0)]);
    let answer = late.line();
    let took = started.elapsed().as_millis();
    report::check(
        answer.starts_with("ALONE") && (450..1500).contains(&took),
        "with a frozen first instance, a launch carries on alone after 500ms",
        format!("{answer}; {took} ms including process start"),
    );
    late.stop();
}

/// Shows what arrives, and comes to the front when something does.
fn window(own: Vec<PathBuf>) {
    let own: Vec<PathBuf> = own
        .iter()
        .filter_map(|p| std::path::absolute(p).ok())
        .collect();
    let request = Request {
        verb: Verb::Open,
        paths: own,
    };
    gui_spike::select_backend("femtovg");
    let ui = AppWindow::new().expect("window");
    let weak = ui.as_weak();
    let mut log = Vec::<String>::new();
    let claim = single::claim(APP, &request, move |group| {
        let names: Vec<_> = group
            .paths
            .iter()
            .filter_map(|p| p.file_name()?.to_str())
            .collect();
        log.push(format!("group {}: {}", log.len() + 1, names.join(", ")));
        let text = log.join("\n");
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.set_message_body(text.into());
            ui.window().with_winit_window(|w| {
                w.set_minimized(false);
                w.focus_window();
            });
        });
    });
    let primary = match claim {
        Claim::Forwarded => {
            println!("handed over to the running instance");
            return;
        }
        Claim::Primary(p) => Some(p),
        Claim::Alone(why) => {
            println!("running alone: {why}");
            None
        }
    };
    ui.set_view(View::Message);
    ui.set_label(LabelText {
        title_stem: "Second launch".into(),
        progress: -1.0,
        ..Default::default()
    });
    ui.set_message_heading("Waiting for another launch".into());
    match &primary {
        Some(primary) => primary.push(request),
        // Nobody else will open them, so this window does.
        None => {
            let names: Vec<_> = request
                .paths
                .iter()
                .filter_map(|p| p.file_name()?.to_str())
                .collect();
            ui.set_message_heading("Running alone".into());
            ui.set_message_body(names.join(", ").into());
        }
    }
    let _ = ui.run();
    if primary.is_some() {
        let _ = single::remove_leftovers(APP);
    }
}
