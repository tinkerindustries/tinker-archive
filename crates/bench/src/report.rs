//! The figures as tables and as JSON.

use std::fmt::Write;

use serde_json::{Value, json};

use crate::machine::Machine;
use crate::measure::Cost;
use crate::tools::Tool;

/// Processor time used by other programs, in cores, above which the machine was
/// not quiet when a run started.
pub const QUIET: f64 = 1.0;
/// The middle half of the runs may differ by this much of the median.
const SPREAD: f64 = 0.10;

/// One timed run.
#[derive(Clone, Copy, Debug)]
pub struct Run {
    pub cost: Cost,
    /// Cores other programs were using just before, if the system said.
    pub before: Option<f64>,
    /// Cores used during the run by anything but the program and the harness.
    /// On Windows this has the virus scanner's work on the files in it.
    pub during: Option<f64>,
}

/// One tool on one case.
pub struct Result {
    pub label: String,
    pub runs: Vec<Run>,
    /// Threads seen during the run that was not timed.
    pub threads: Option<u32>,
    /// Why there are no figures.
    pub failed: Option<String>,
}

pub struct Case {
    pub dataset: String,
    pub format: &'static str,
    pub op: &'static str,
    pub packed: u64,
    pub unpacked: u64,
    pub files: usize,
    pub written_by: String,
    pub results: Vec<Result>,
}

/// The value a fraction of the way through the sorted values, taken between
/// its two neighbours.
fn quantile(values: &[f64], at: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let Some(last) = sorted.len().checked_sub(1) else {
        return 0.0;
    };
    let position = at * last as f64;
    let low = position.floor() as usize;
    let high = position.ceil() as usize;
    sorted[low] + (sorted[high] - sorted[low]) * (position - low as f64)
}

#[derive(Clone, Copy)]
pub struct Summary {
    pub median: f64,
    pub min: f64,
    pub max: f64,
    /// Width of the middle half, as a share of the median.
    pub spread: f64,
    pub cpu: f64,
    pub peak: u64,
    /// Cores other programs were using before a run, in the middle run of
    /// those where the system said.
    pub others: Option<f64>,
    pub busy: bool,
    /// The system did not say what the machine was doing often enough to vouch
    /// that it was quiet.
    pub unseen: bool,
    pub noisy: bool,
    pub starved: bool,
}

impl Summary {
    pub fn flags(self) -> String {
        [
            (self.busy, "busy"),
            (self.noisy, "noisy"),
            (self.starved, "starved"),
            (self.unseen, "unseen"),
        ]
        .into_iter()
        .filter_map(|(set, name)| set.then_some(name))
        .collect::<Vec<_>>()
        .join(" ")
    }

    fn marks(self) -> &'static str {
        match (self.busy || self.starved || self.unseen, self.noisy) {
            (true, true) => " !~",
            (true, false) => " !",
            (false, true) => " ~",
            (false, false) => "",
        }
    }
}

impl Result {
    pub fn summary(&self, op: &str) -> Option<Summary> {
        if self.failed.is_some() || self.runs.is_empty() {
            return None;
        }
        let walls: Vec<f64> = self.runs.iter().map(|r| r.cost.wall).collect();
        let cpus: Vec<f64> = self.runs.iter().map(|r| r.cost.cpu).collect();
        let median = quantile(&walls, 0.5);
        let width = quantile(&walls, 0.75) - quantile(&walls, 0.25);
        let cpu = quantile(&cpus, 0.5);
        let seen: Vec<f64> = self.runs.iter().filter_map(|r| r.before).collect();
        let loud = seen.iter().filter(|&&cores| cores > QUIET).count();
        Some(Summary {
            median,
            min: quantile(&walls, 0.0),
            max: quantile(&walls, 1.0),
            spread: width / median,
            cpu,
            peak: self.runs.iter().map(|r| r.cost.peak).max().unwrap_or(0),
            others: (!seen.is_empty()).then(|| quantile(&seen, 0.5)),
            busy: loud * 3 >= self.runs.len(),
            unseen: (self.runs.len() - seen.len()) * 3 >= self.runs.len(),
            noisy: width / median > SPREAD && width > 0.005,
            // Testing writes nothing and the archive is in memory, so a program
            // that is left alone is never idle for long.
            starved: op == "t" && median > 0.2 && cpu < 0.7 * median,
        })
    }
}

fn others(cores: Option<f64>) -> String {
    match cores {
        Some(cores) => format!("{cores:.1} cores in other hands"),
        None => "load unknown".into(),
    }
}

fn seconds(value: f64) -> String {
    if value < 1.0 {
        format!("{:.0} ms", value * 1000.0)
    } else {
        format!("{value:.2} s")
    }
}

fn size(bytes: u64) -> String {
    let mib = bytes as f64 / (1024.0 * 1024.0);
    if mib < 10.0 {
        format!("{mib:.1} MB")
    } else {
        format!("{mib:.0} MB")
    }
}

impl Case {
    pub fn name(&self) -> String {
        format!("{}/{} {}", self.dataset, self.format, self.op)
    }

    /// The load other programs put on the machine during this case, and which
    /// tools' figures are marked, for saying as the run goes.
    pub fn load(&self) -> String {
        let before: Vec<f64> = self
            .results
            .iter()
            .flat_map(|r| r.runs.iter().filter_map(|run| run.before))
            .collect();
        let marked: Vec<String> = self
            .results
            .iter()
            .filter_map(|r| {
                let flags = r.summary(self.op)?.flags();
                (!flags.is_empty()).then(|| format!("{} {flags}", r.label))
            })
            .collect();
        let mut said = if before.is_empty() {
            "  what other programs used is unknown".to_owned()
        } else {
            format!(
                "  other programs used {:.1} cores (most {:.1})",
                quantile(&before, 0.5),
                quantile(&before, 1.0)
            )
        };
        if !marked.is_empty() {
            let _ = write!(said, "; MARKED: {}", marked.join(", "));
        }
        said
    }
}

pub struct Report {
    pub machine: Machine,
    pub tools: Vec<Tool>,
    pub mode: &'static str,
    pub seed: u64,
    pub note: String,
    /// The harness's own peak memory, below which a peak cannot be trusted on
    /// Unix, where a child starts with its parent's.
    pub own_peak: Option<u64>,
    pub cases: Vec<Case>,
}

impl Report {
    /// Says which figures not to rely on, before any figure.
    fn trust(&self, out: &mut String) {
        let mut all = 0;
        let mut marked = Vec::new();
        for case in &self.cases {
            for result in &case.results {
                let Some(summary) = result.summary(case.op) else {
                    continue;
                };
                all += 1;
                if !summary.flags().is_empty() {
                    marked.push(format!(
                        "- {} `{}`: {} ({}, middle half {:.0}% wide)",
                        case.name(),
                        result.label,
                        summary.flags(),
                        others(summary.others),
                        summary.spread * 100.0
                    ));
                }
            }
        }
        out.push_str("\n## What not to rely on\n\n");
        if marked.is_empty() {
            let _ = writeln!(out, "None of the {all} results is marked.");
            return;
        }
        let _ = writeln!(
            out,
            "{} of {all} results are marked: `busy`, other programs used more than {QUIET} cores \
             before a third of the runs or more; `noisy`, the middle half of the runs is wider than \
             {:.0}% of the median; `starved`, a test spent much of its time not running; `unseen`, \
             the system did not say what else was running before a third of the runs or more.\n",
            marked.len(),
            SPREAD * 100.0
        );
        for line in marked {
            let _ = writeln!(out, "{line}");
        }
    }

    pub fn markdown(&self) -> String {
        let mut out = String::new();
        let machine = &self.machine;
        let _ = writeln!(out, "# tka-bench, {} mode\n", self.mode);
        let _ = writeln!(out, "- Date: {}", machine.date);
        let _ = writeln!(
            out,
            "- Machine: {}, {} threads, {:.0} GB",
            machine.processor,
            machine.threads,
            machine.memory as f64 / 1e9
        );
        let _ = writeln!(out, "- System: {}", machine.system);
        let _ = writeln!(out, "- Commit: {}", machine.commit);
        let _ = writeln!(out, "- Seed: {}", self.seed);
        if !self.note.is_empty() {
            let _ = writeln!(out, "- Note: {}", self.note);
        }
        for tool in &self.tools {
            let _ = writeln!(out, "- `{}`: {}", tool.label, tool.version);
        }

        self.trust(&mut out);
        out.push_str(
            "\n## Medians\n\nSeconds of wall time, and in brackets how many times as long as \
             the first column took. `!` the machine was busy, `~` the runs differed much.\n\n",
        );
        let labels: Vec<&str> = self.tools.iter().map(|t| t.label.as_str()).collect();
        let _ = writeln!(out, "| Case | Size | {} |", labels.join(" | "));
        let _ = writeln!(out, "|---|---|{}", "---|".repeat(labels.len()));
        for case in &self.cases {
            let first = case
                .results
                .iter()
                .find(|r| r.label == labels[0])
                .and_then(|r| r.summary(case.op));
            let cells: Vec<String> = labels
                .iter()
                .map(|label| {
                    let Some(result) = case.results.iter().find(|r| r.label == *label) else {
                        return "-".into();
                    };
                    let Some(summary) = result.summary(case.op) else {
                        return "failed".into();
                    };
                    let ratio = match first {
                        Some(first) if *label != labels[0] => {
                            format!(" ({:.2}×)", summary.median / first.median)
                        }
                        _ => String::new(),
                    };
                    format!("{}{ratio}{}", seconds(summary.median), summary.marks())
                })
                .collect();
            let _ = writeln!(
                out,
                "| {} | {} | {} |",
                case.name(),
                size(case.unpacked),
                cells.join(" | ")
            );
        }

        out.push_str("\n## Every figure\n\n");
        out.push_str(
            "| Case | Tool | Median | Least | Most | Middle half | CPU | Peak memory | Threads | \
             Runs | Flags |\n|---|---|---|---|---|---|---|---|---|---|---|\n",
        );
        for case in &self.cases {
            for result in &case.results {
                let name = case.name();
                let Some(s) = result.summary(case.op) else {
                    let why = result.failed.as_deref().unwrap_or("no runs");
                    let _ = writeln!(
                        out,
                        "| {name} | {} | failed: {why} | | | | | | | | |",
                        result.label
                    );
                    continue;
                };
                let _ = writeln!(
                    out,
                    "| {name} | {} | {} | {} | {} | {:.0}% | {} | {} | {} | {} | {} |",
                    result.label,
                    seconds(s.median),
                    seconds(s.min),
                    seconds(s.max),
                    s.spread * 100.0,
                    seconds(s.cpu),
                    size(s.peak),
                    result.threads.map_or("?".into(), |n| n.to_string()),
                    result.runs.len(),
                    s.flags()
                );
            }
        }

        out.push_str("\n## Archives\n\n| Archive | Files | Unpacked | Packed | Written by |\n");
        out.push_str("|---|---|---|---|---|\n");
        let mut seen = Vec::new();
        for case in &self.cases {
            let name = format!("{}/{}", case.dataset, case.format);
            if seen.contains(&name) {
                continue;
            }
            let _ = writeln!(
                out,
                "| {name} | {} | {} | {} | {} |",
                case.files,
                size(case.unpacked),
                size(case.packed),
                case.written_by
            );
            seen.push(name);
        }
        if let Some(own) = self.own_peak {
            let _ = writeln!(
                out,
                "\nThe harness's own peak memory was {}: a tool's peak cannot read lower here.",
                size(own)
            );
        }
        out
    }

    pub fn json(&self) -> Value {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .map(|t| {
                json!({
                    "label": t.label,
                    "version": t.version,
                    "program": t.program.display().to_string(),
                    "extra_args": t.extra,
                })
            })
            .collect();
        let cases: Vec<Value> = self
            .cases
            .iter()
            .map(|case| {
                let results: Vec<Value> = case
                    .results
                    .iter()
                    .map(|result| {
                        let summary = result.summary(case.op).map(|s| {
                            json!({
                                "median": s.median,
                                "min": s.min,
                                "max": s.max,
                                "spread": s.spread,
                                "cpu": s.cpu,
                                "peak_bytes": s.peak,
                                "others_before": s.others,
                                "busy": s.busy,
                                "noisy": s.noisy,
                                "starved": s.starved,
                                "unseen": s.unseen,
                            })
                        });
                        let runs: Vec<Value> = result
                            .runs
                            .iter()
                            .map(|r| {
                                json!({
                                    "wall": r.cost.wall,
                                    "cpu": r.cost.cpu,
                                    "peak_bytes": r.cost.peak,
                                    "others_before": r.before,
                                    "others_during": r.during,
                                })
                            })
                            .collect();
                        json!({
                            "tool": result.label,
                            "threads": result.threads,
                            "failed": result.failed,
                            "summary": summary,
                            "runs": runs,
                        })
                    })
                    .collect();
                json!({
                    "dataset": case.dataset,
                    "format": case.format,
                    "op": case.op,
                    "files": case.files,
                    "unpacked_bytes": case.unpacked,
                    "packed_bytes": case.packed,
                    "written_by": case.written_by,
                    "results": results,
                })
            })
            .collect();
        json!({
            "date": self.machine.date,
            "mode": self.mode,
            "seed": self.seed,
            "note": self.note,
            "machine": {
                "processor": self.machine.processor,
                "threads": self.machine.threads,
                "memory_bytes": self.machine.memory,
                "system": self.machine.system,
            },
            "commit": self.machine.commit,
            "tools": tools,
            "cases": cases,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(walls: &[f64], before: Option<f64>) -> Result {
        Result {
            label: "a".into(),
            runs: walls
                .iter()
                .map(|&wall| Run {
                    cost: Cost {
                        wall,
                        cpu: wall,
                        success: true,
                        ..Cost::default()
                    },
                    before,
                    during: None,
                })
                .collect(),
            threads: None,
            failed: None,
        }
    }

    #[test]
    fn a_median_and_the_marks() {
        let steady = result(&[1.0, 1.02, 0.99, 1.01, 1.0], Some(0.1))
            .summary("x")
            .unwrap();
        assert_eq!(steady.median, 1.0);
        assert_eq!(steady.flags(), "");

        let jumpy = result(&[1.0, 2.0, 1.0, 2.0], Some(3.0))
            .summary("x")
            .unwrap();
        assert_eq!(jumpy.median, 1.5);
        assert_eq!(jumpy.flags(), "busy noisy");
    }

    #[test]
    fn a_machine_that_could_not_be_seen_is_not_called_quiet() {
        let unseen = result(&[1.0, 1.0, 1.0], None).summary("x").unwrap();
        assert_eq!(unseen.flags(), "unseen");
        assert_eq!(unseen.others, None);
    }

    #[test]
    fn a_test_that_waits_for_the_processor_is_marked() {
        let mut waiting = result(&[1.0, 1.0, 1.0], Some(0.0));
        for run in &mut waiting.runs {
            run.cost.cpu = 0.4;
        }
        assert!(waiting.summary("t").unwrap().starved);
        assert!(!waiting.summary("x").unwrap().starved);
    }
}
