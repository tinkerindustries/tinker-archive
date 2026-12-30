//! `tka-bench`: makes a corpus and times `tka` beside the other tools this
//! machine has. See `docs/benchmarks.md`.

mod corpus;
mod machine;
mod measure;
mod report;
mod tools;

use std::cell::Cell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use corpus::{Archive, Expected, Format, Mode};
use report::{Case, QUIET, Report, Run};
use tools::{Chosen, Kind, Op, Tool};

const USAGE: &str = "\
Usage: tka-bench run DIR [options]
       tka-bench corpus DIR [options]

DIR holds the corpus, the output of each run and the results. It must be empty,
new or a folder tka-bench made before, and outside the repository.

  --quick              About a minute (the default)
  --full               Larger data and more runs
  --runs N             Timed runs of each tool on each case
  --only TEXT          Only cases whose name has TEXT, as in large/zip-deflate x.
                       Can be repeated
  --seed N             Seed of the corpus [default: 1]
  --tka LABEL=PATH[,ARG...]
                       A build of tka to time, with arguments of its own. Can be
                       repeated [default: the tka beside tka-bench]
  --7z PATH, --tar PATH, --unzip PATH, --unrar PATH
                       Use this program
  --no-others          Time tka alone
  --note TEXT          Put into the results, for the disk and the like
  --name NAME          Name of the result files [default: the mode]
";

#[derive(Default)]
struct Options {
    command: String,
    folder: PathBuf,
    full: bool,
    runs: Option<usize>,
    only: Vec<String>,
    seed: u64,
    tka: Vec<String>,
    chosen: Chosen,
    no_others: bool,
    note: String,
    name: Option<String>,
}

impl Options {
    fn mode(&self) -> Mode {
        if self.full { Mode::Full } else { Mode::Quick }
    }

    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let command = args.next().ok_or("no command")?;
        if !matches!(command.as_str(), "run" | "corpus") {
            return Err(format!("unknown command: {command}"));
        }
        let mut options = Self {
            command,
            seed: 1,
            ..Self::default()
        };
        let mut folder = None;
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or(format!("{arg} takes a value"));
            match arg.as_str() {
                "--quick" => options.full = false,
                "--full" => options.full = true,
                "--runs" => {
                    let runs: usize = value()?.parse().map_err(|_| "--runs takes a number")?;
                    options.runs = Some(runs.max(1));
                }
                "--only" => options.only.push(value()?),
                "--seed" => options.seed = value()?.parse().map_err(|_| "--seed takes a number")?,
                "--tka" => options.tka.push(value()?),
                "--7z" => options.chosen.seven_zip = Some(value()?.into()),
                "--tar" => options.chosen.tar = Some(value()?.into()),
                "--unzip" => options.chosen.unzip = Some(value()?.into()),
                "--unrar" => options.chosen.unrar = Some(value()?.into()),
                "--no-others" => options.no_others = true,
                "--note" => options.note = value()?,
                "--name" => options.name = Some(value()?),
                _ if arg.starts_with('-') => return Err(format!("unknown option: {arg}")),
                _ if folder.is_none() => folder = Some(PathBuf::from(arg)),
                _ => return Err(format!("one folder, not also {arg}")),
            }
        }
        options.folder = folder.ok_or("no folder given")?;
        Ok(options)
    }

    fn wants(&self, dataset: &str, format: Format, op: Op) -> bool {
        let name = format!("{dataset}/{} {}", format.name(), op.name());
        self.only.is_empty() || self.only.iter().any(|only| name.contains(only.as_str()))
    }
}

/// The operations timed on an archive. Testing is timed where decoding is most
/// of the work, so that the disk does not hide it.
fn ops(dataset: &str, format: Format) -> &'static [Op] {
    match dataset {
        "large" | "parts" | "medium" => &[Op::Extract, Op::Test],
        "ppmd" => &[Op::Test],
        _ if format == Format::Rar => &[Op::Extract, Op::Test],
        _ => &[Op::Extract],
    }
}

/// Where the corpus and the output of the runs go. Spotlight does not read
/// what is in a folder named `.noindex`, and it would be measured along with
/// the tools.
const CORPUS: &str = if cfg!(target_os = "macos") {
    "corpus.noindex"
} else {
    "corpus"
};
const OUT: &str = if cfg!(target_os = "macos") {
    "out.noindex"
} else {
    "out"
};

/// The folder, made and marked as the harness's own.
fn work_folder(folder: &Path) -> Result<PathBuf, String> {
    let shown = folder.display();
    let fail = |e: io::Error| format!("{shown}: {e}");
    fs::create_dir_all(folder).map_err(fail)?;
    let folder = std::path::absolute(folder).map_err(fail)?;
    if folder.ancestors().any(|a| a.join(".git").exists()) {
        return Err(format!(
            "{shown} is in a repository; choose a folder outside"
        ));
    }
    let marker = folder.join("tka-bench.marker");
    if !marker.exists() {
        if fs::read_dir(&folder).map_err(fail)?.next().is_some() {
            return Err(format!(
                "{shown} is not empty and was not made by tka-bench"
            ));
        }
        fs::write(
            &marker,
            format!("Made by tka-bench. It deletes what is under {OUT}/.\n"),
        )
        .map_err(fail)?;
    }
    // What is written here is thrown away at once, so the Windows search
    // indexer has no business reading it: it would be measured along with the
    // tools. A file or folder made inside takes the attribute from its folder.
    if cfg!(windows) {
        let out = folder.join(OUT);
        fs::create_dir_all(&out).map_err(fail)?;
        for marked in [&folder, &out] {
            let _ = Command::new("attrib").arg("+I").arg(marked).status();
        }
    }
    // GNOME's indexer reads what is in the home folder unless it finds this.
    if cfg!(target_os = "linux") {
        fs::write(folder.join(".nomedia"), "").map_err(fail)?;
    }
    Ok(folder)
}

fn archives(options: &Options, folder: &Path) -> io::Result<Vec<Archive>> {
    let seven_zip = tools::seven_zip(options.chosen.seven_zip.as_deref());
    let wanted = |dataset: &str, format: Format| {
        ops(dataset, format)
            .iter()
            .any(|&op| options.wants(dataset, format, op))
    };
    let corpus = folder.join(CORPUS);
    let mut archives = corpus::prepare(
        &corpus,
        options.mode(),
        options.seed,
        seven_zip.as_ref().map(|t| t.program.as_path()),
        seven_zip.as_ref().map_or("", |t| t.version.as_str()),
        &wanted,
    )?;
    archives.extend(corpus::rar_samples(&corpus, options.mode(), &wanted)?);
    Ok(archives)
}

/// Removes the output of the last run. Something else, such as a virus scanner,
/// may hold a file of it for a moment.
fn clear(out: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::remove_dir_all(out) {
            Ok(()) => break,
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) if tries == 50 => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
        tries += 1;
    }
    fs::create_dir_all(out)
}

fn files_under(folder: &Path, prefix: &str, found: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            files_under(&entry.path(), &format!("{name}/"), found)?;
        } else {
            found.push((name, entry.path()));
        }
    }
    Ok(())
}

/// Whether `out` holds the expected files, with their contents, and no others.
fn check(out: &Path, expected: &[Expected]) -> Result<(), String> {
    let mut found = Vec::new();
    files_under(out, "", &mut found).map_err(|e| e.to_string())?;
    if found.len() != expected.len() {
        return Err(format!(
            "{} files where {} belong",
            found.len(),
            expected.len()
        ));
    }
    let found: HashMap<String, PathBuf> = found.into_iter().collect();
    // Several threads: opening thousands of new files is slow where a virus
    // scanner looks at each one.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    std::thread::scope(|scope| {
        let share = expected.len().div_ceil(threads).max(1);
        let checks: Vec<_> = expected
            .chunks(share)
            .map(|files| scope.spawn(|| check_contents(&found, files)))
            .collect();
        checks
            .into_iter()
            .try_for_each(|check| check.join().map_err(|_| "a check panicked".to_owned())?)
    })
}

fn check_contents(found: &HashMap<String, PathBuf>, expected: &[Expected]) -> Result<(), String> {
    let mut buffer = vec![0; 256 * 1024];
    for file in expected {
        let path = found
            .get(&file.path)
            .ok_or_else(|| format!("{} is missing", file.path))?;
        let mut hash = Sha256::new();
        let mut size = 0;
        let mut data = File::open(path).map_err(|e| e.to_string())?;
        loop {
            let read = data.read(&mut buffer).map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            hash.update(&buffer[..read]);
            size += read as u64;
        }
        if size != file.size || hash.finalize()[..] != file.sha256 {
            return Err(format!("{} has the wrong contents", file.path));
        }
    }
    Ok(())
}

/// Waits, before a run, for other programs to stop using the processor.
struct Settle {
    /// How long one look lasts.
    window: Duration,
    /// How long to wait for quiet.
    patience: Duration,
    /// The last wait ran out. A machine that stays busy is looked at once
    /// before each run and no more, until it is quiet again.
    gave_up: Cell<bool>,
}

impl Settle {
    fn new(full: bool) -> Self {
        let (window, patience) = if full { (250, 5000) } else { (100, 300) };
        Self {
            window: Duration::from_millis(window),
            patience: Duration::from_millis(patience),
            gave_up: Cell::new(false),
        }
    }

    /// Cores that other programs are using now, if the system says.
    fn wait(&self) -> Option<f64> {
        let deadline = Instant::now() + self.patience;
        loop {
            let (then, own, started) =
                (measure::machine_ticks(), measure::own_cpu(), Instant::now());
            std::thread::sleep(self.window);
            let busy = then
                .zip(measure::machine_ticks())
                .and_then(|(then, now)| now.busy_since(then));
            let cores = busy.map(|busy| {
                let others = busy - (measure::own_cpu() - own);
                (others / started.elapsed().as_secs_f64()).max(0.0)
            });
            let quiet = cores.is_some_and(|cores| cores <= QUIET);
            if quiet || self.gave_up.get() || Instant::now() > deadline {
                self.gave_up.set(!quiet);
                return cores;
            }
        }
    }
}

struct Runner<'a> {
    archive: &'a Archive,
    op: Op,
    out: PathBuf,
    errors: PathBuf,
    settle: &'a Settle,
}

impl Runner<'_> {
    /// Runs a tool once, and says why the run does not count if it does not.
    fn once(&self, tool: &Tool, sample: bool) -> Result<(measure::Cost, Option<f64>), String> {
        clear(&self.out).map_err(|e| format!("cannot clear the output: {e}"))?;
        let commands = tool
            .commands(
                self.archive.format,
                self.op,
                &self.archive.path,
                &self.out,
                &self.archive.left_out,
            )
            .ok_or("not used for this")?;
        measure::flush();
        let before = self.settle.wait();
        let cost = measure::run(&commands, &self.errors, sample).map_err(|e| e.to_string())?;
        if !cost.success {
            let said = fs::read(&self.errors).unwrap_or_default();
            let said = String::from_utf8_lossy(&said);
            let line = said.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            return Err(format!("it failed: {}", line.trim().replace('|', "/")));
        }
        if self.op == Op::Extract {
            check(&self.out, &self.archive.expected)?;
        }
        Ok((cost, before))
    }

    fn timed(&self, tool: &Tool) -> Result<Run, String> {
        let (then, own) = (measure::machine_ticks(), measure::own_cpu());
        let started = Instant::now();
        let (cost, before) = self.once(tool, false)?;
        // The window also holds the settling and the checking, so the harness's
        // own time is taken off with the tool's.
        let during = then
            .zip(measure::machine_ticks())
            .and_then(|(then, now)| now.busy_since(then))
            .map(|busy| {
                let others = busy - cost.cpu - (measure::own_cpu() - own);
                (others / started.elapsed().as_secs_f64()).max(0.0)
            });
        Ok(Run {
            cost,
            before,
            during,
        })
    }
}

/// The order of the tools in one round. Every other round is the one before it
/// backwards, and each such pair starts with another tool.
fn order(round: usize, tools: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..tools).collect();
    order.rotate_left(round / 2 % tools.max(1));
    if round % 2 == 1 {
        order.reverse();
    }
    order
}

fn case(
    archive: &Archive,
    op: Op,
    tools: &[Tool],
    folder: &Path,
    options: &Options,
    settle: &Settle,
) -> Case {
    let runner = Runner {
        settle,
        archive,
        op,
        out: folder.join(OUT).join("run"),
        errors: folder.join("out-errors.txt"),
    };
    // The archive is read into the file cache before anything is timed.
    let _ = File::open(&archive.path).and_then(|mut f| io::copy(&mut f, &mut io::sink()));

    let used: Vec<&Tool> = tools
        .iter()
        .filter(|tool| {
            tool.commands(archive.format, op, &archive.path, &runner.out, &[])
                .is_some()
        })
        .collect();
    let mut longest = 0.0_f64;
    let mut results: Vec<report::Result> = used
        .iter()
        .map(|tool| {
            let mut result = report::Result {
                label: tool.label.clone(),
                runs: Vec::new(),
                threads: None,
                failed: None,
            };
            // A first run that is thrown away, watched for its threads.
            match runner.once(tool, true) {
                Ok((cost, _)) => {
                    result.threads = cost.threads;
                    longest = longest.max(cost.wall);
                }
                Err(why) => result.failed = Some(why),
            }
            result
        })
        .collect();

    // Short runs vary more, and cost little to repeat.
    let runs = options.runs.unwrap_or(match options.full {
        false if longest < 0.15 => 5,
        false => 3,
        true if longest < 0.15 => 15,
        true if longest > 2.0 => 5,
        true => 7,
    });
    for round in 0..runs {
        for i in order(round, used.len()) {
            if results[i].failed.is_some() {
                continue;
            }
            match runner.timed(used[i]) {
                Ok(run) => results[i].runs.push(run),
                Err(why) => results[i].failed = Some(why),
            }
        }
    }
    let _ = fs::remove_dir_all(&runner.out);
    let _ = fs::remove_file(&runner.errors);

    Case {
        dataset: archive.dataset.clone(),
        format: archive.format.name(),
        op: op.name(),
        packed: archive.packed,
        unpacked: archive.unpacked(),
        files: archive.expected.len(),
        written_by: archive.written_by.clone(),
        results,
    }
}

/// The harness's own peak, which only Linux hands down to the programs it
/// starts.
#[cfg(target_os = "linux")]
// The standard library does not say how much memory a program used.
#[allow(unsafe_code)]
fn own_peak() -> Option<u64> {
    // SAFETY: a struct of integers, for which zero is a valid value.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: the pointer is to a value that lives through the call.
    let result = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    (result == 0).then(|| usage.ru_maxrss.max(0) as u64 * 1024)
}

#[cfg(not(target_os = "linux"))]
fn own_peak() -> Option<u64> {
    None
}

fn builds(options: &Options) -> Result<Vec<Tool>, String> {
    if options.tka.is_empty() {
        let beside = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name(format!("tka{}", std::env::consts::EXE_SUFFIX));
        let tool = tools::tka("tka", &beside, Vec::new()).map_err(|e| {
            format!("{e}\nbuild it with: cargo build --release -p tinker-archive-cli")
        })?;
        return Ok(vec![tool]);
    }
    options
        .tka
        .iter()
        .map(|given| {
            let (label, rest) = given.split_once('=').ok_or("--tka takes LABEL=PATH")?;
            let mut parts = rest.split(',');
            let path =
                std::path::absolute(parts.next().unwrap_or_default()).map_err(|e| e.to_string())?;
            tools::tka(label, &path, parts.map(str::to_owned).collect())
        })
        .collect()
}

fn run(options: &Options) -> Result<bool, String> {
    let started = Instant::now();
    let folder = work_folder(&options.folder)?;
    let fail = |e: io::Error| e.to_string();

    if options.command == "corpus" {
        let made = archives(options, &folder).map_err(fail)?;
        for a in &made {
            println!(
                "{}/{}: {} files, {} bytes packed to {}",
                a.dataset,
                a.format.name(),
                a.expected.len(),
                a.unpacked(),
                a.packed
            );
        }
        return Ok(true);
    }

    let mut tools = builds(options)?;
    let tka_labels: Vec<String> = tools.iter().map(|t| t.label.clone()).collect();
    if !options.no_others {
        tools.extend(tools::others(&options.chosen));
    }

    // The corpus is made by a second process. It takes much memory, and on Unix
    // a program started by this one begins with this one's peak.
    let status = Command::new(std::env::current_exe().map_err(fail)?)
        .args(
            std::env::args_os().skip(1).enumerate().map(
                |(i, arg)| {
                    if i == 0 { "corpus".into() } else { arg }
                },
            ),
        )
        .stdout(std::process::Stdio::null())
        .status()
        .map_err(fail)?;
    if !status.success() {
        return Err("the corpus could not be made".into());
    }
    let archives = archives(options, &folder).map_err(fail)?;
    eprintln!(
        "corpus ready after {:.0} s",
        started.elapsed().as_secs_f64()
    );

    let mut cases = Vec::new();
    let settle = Settle::new(options.full);
    for archive in &archives {
        for &op in ops(&archive.dataset, archive.format) {
            if !options.wants(&archive.dataset, archive.format, op) {
                continue;
            }
            eprintln!(
                "{}/{} {} ({:.0} s)",
                archive.dataset,
                archive.format.name(),
                op.name(),
                started.elapsed().as_secs_f64()
            );
            let timed = case(archive, op, &tools, &folder, options, &settle);
            eprintln!("{}", timed.load());
            cases.push(timed);
        }
    }

    // A wrong or failed run of tka is a failure of the run; of another tool it
    // is only reported.
    let sound = cases.iter().all(|case| {
        case.results
            .iter()
            .filter(|r| tka_labels.contains(&r.label))
            .all(|r| r.failed.is_none())
    });
    let report = Report {
        machine: machine::Machine::here(),
        tools: tools
            .into_iter()
            .filter(|t| t.kind == Kind::Tka || !options.no_others)
            .collect(),
        mode: options.mode().name(),
        seed: options.seed,
        note: options.note.clone(),
        own_peak: own_peak(),
        cases,
    };
    let results = folder.join("results");
    fs::create_dir_all(&results).map_err(fail)?;
    let name = options.name.as_deref().unwrap_or(report.mode);
    let markdown = report.markdown();
    fs::write(results.join(format!("{name}.md")), &markdown).map_err(fail)?;
    fs::write(
        results.join(format!("{name}.json")),
        format!("{:#}\n", report.json()),
    )
    .map_err(fail)?;
    println!("{markdown}");
    eprintln!(
        "results in {} after {:.0} s",
        results.display(),
        started.elapsed().as_secs_f64()
    );
    Ok(sound)
}

fn main() -> ExitCode {
    let options = match Options::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(why) => {
            eprintln!("tka-bench: {why}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("tka-bench: a run of tka failed or gave wrong output");
            ExitCode::FAILURE
        }
        Err(why) => {
            eprintln!("tka-bench: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_of_two_tools_goes_first_as_often_as_the_other() {
        let first: Vec<usize> = (0..8).map(|round| order(round, 2)[0]).collect();
        assert_eq!(first, [0, 1, 1, 0, 0, 1, 1, 0]);
    }

    #[test]
    fn three_tools_come_in_every_order() {
        let mut orders: Vec<Vec<usize>> = (0..6).map(|round| order(round, 3)).collect();
        orders.sort();
        orders.dedup();
        assert_eq!(orders.len(), 6);
    }
}
