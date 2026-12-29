//! The programs that are timed: finding them, their versions, and the command
//! each takes for each job.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::corpus::Format;
use crate::measure::Invocation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Tka,
    SevenZip,
    Tar,
    Unzip,
    Unrar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Extract,
    Test,
}

impl Op {
    pub fn name(self) -> &'static str {
        match self {
            Self::Extract => "x",
            Self::Test => "t",
        }
    }
}

#[derive(Clone)]
pub struct Tool {
    pub label: String,
    pub kind: Kind,
    pub program: PathBuf,
    /// Extra arguments, for `tka` variants.
    pub extra: Vec<String>,
    pub version: String,
}

/// The first line a program prints about itself that has something in it.
fn version(program: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    let text = [output.stdout, output.stderr].concat();
    String::from_utf8_lossy(&text)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

fn find(
    label: &str,
    kind: Kind,
    chosen: Option<&Path>,
    candidates: &[&str],
    args: &[&str],
) -> Option<Tool> {
    let candidates: Vec<PathBuf> = match chosen {
        Some(path) => vec![path.to_owned()],
        None => candidates.iter().map(PathBuf::from).collect(),
    };
    candidates.into_iter().find_map(|program| {
        let version = version(&program, args)?;
        Some(Tool {
            label: label.to_owned(),
            kind,
            program,
            extra: Vec::new(),
            version,
        })
    })
}

/// What was chosen on the command line, in place of looking.
#[derive(Default)]
pub struct Chosen {
    pub seven_zip: Option<PathBuf>,
    pub tar: Option<PathBuf>,
    pub unzip: Option<PathBuf>,
    pub unrar: Option<PathBuf>,
}

pub fn seven_zip(chosen: Option<&Path>) -> Option<Tool> {
    let candidates: &[&str] = if cfg!(windows) {
        &["7zz", "7z", r"C:\Program Files\7-Zip\7z.exe"]
    } else {
        &["7zz", "7z", "7za"]
    };
    find("7-Zip", Kind::SevenZip, chosen, candidates, &[])
}

/// The other tools this machine has. `rar`, which makes archives, is never
/// looked for.
pub fn others(chosen: &Chosen) -> Vec<Tool> {
    // On Windows the system's tar is bsdtar, whatever else is on the PATH.
    let tar: &[&str] = if cfg!(windows) {
        &[r"C:\Windows\System32\tar.exe", "tar"]
    } else {
        &["tar"]
    };
    let unzip: &[&str] = if cfg!(windows) {
        &["unzip", r"C:\Program Files\Git\usr\bin\unzip.exe"]
    } else {
        &["unzip"]
    };
    let unrar: &[&str] = if cfg!(windows) {
        &["unrar", r"C:\Program Files\WinRAR\UnRAR.exe"]
    } else {
        &["unrar"]
    };
    [
        seven_zip(chosen.seven_zip.as_deref()),
        find("tar", Kind::Tar, chosen.tar.as_deref(), tar, &["--version"]),
        find(
            "unzip",
            Kind::Unzip,
            chosen.unzip.as_deref(),
            unzip,
            &["-v"],
        ),
        find("unrar", Kind::Unrar, chosen.unrar.as_deref(), unrar, &[]),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn tka(label: &str, program: &Path, extra: Vec<String>) -> Result<Tool, String> {
    let version = version(program, &["--version"])
        .ok_or_else(|| format!("cannot run {}", program.display()))?;
    Ok(Tool {
        label: label.to_owned(),
        kind: Kind::Tka,
        program: program.to_owned(),
        extra,
        version,
    })
}

impl Tool {
    /// The commands that do `op` to `archive`, into `out` when extracting, or
    /// `None` if this tool is not used for that.
    pub fn commands(
        &self,
        format: Format,
        op: Op,
        archive: &Path,
        out: &Path,
        left_out: &[String],
    ) -> Option<Vec<Invocation>> {
        use Format::*;

        let zip = matches!(format, ZipDeflate | ZipStored);
        let tar = matches!(format, Tar | TarGz);
        let used = match self.kind {
            Kind::Tka | Kind::SevenZip => true,
            // tar has no test: listing does not check the data of a plain tar.
            Kind::Tar => tar && op == Op::Extract,
            Kind::Unzip => zip,
            Kind::Unrar => format == Rar,
        };
        if !used {
            return None;
        }

        let text = |s: &str| OsString::from(s);
        let path = |p: &Path| p.as_os_str().to_owned();
        // 7-Zip and unrar take the folder joined to its switch or ending in a
        // separator.
        let joined = |switch: &str, p: &Path| {
            let mut joined = OsString::from(switch);
            joined.push(p);
            joined
        };
        let one = |args: Vec<OsString>| {
            Some(vec![Invocation {
                program: self.program.clone(),
                args,
            }])
        };

        match self.kind {
            Kind::Tka => {
                let mut args = match op {
                    Op::Extract => vec![
                        text("x"),
                        text("-q"),
                        text("--no-input"),
                        text("-o"),
                        path(out),
                    ],
                    Op::Test => vec![text("t"), text("-q"), text("--no-input")],
                };
                if op == Op::Extract {
                    for name in left_out {
                        args.extend([text("-e"), text(&format!("/{name}"))]);
                    }
                }
                args.extend(self.extra.iter().map(OsString::from));
                args.push(path(archive));
                one(args)
            }
            Kind::SevenZip => {
                let quiet = ["-bso0", "-bsp0", "-y"].map(text);
                if op == Op::Test {
                    let mut args = vec![text("t")];
                    args.extend(quiet);
                    args.push(path(archive));
                    return one(args);
                }
                if format == TarGz {
                    // 7-Zip takes the gzip off and the tar apart in two steps,
                    // which a pipe joins.
                    let first = vec![text("x"), text("-so"), text("-bsp0"), path(archive)];
                    let mut second = vec![text("x"), text("-si"), text("-ttar")];
                    second.extend(quiet);
                    second.push(joined("-o", out));
                    return Some(
                        [first, second]
                            .map(|args| Invocation {
                                program: self.program.clone(),
                                args,
                            })
                            .into(),
                    );
                }
                let mut args = vec![text("x")];
                args.extend(quiet);
                args.push(joined("-o", out));
                args.extend(left_out.iter().map(|name| text(&format!("-x!{name}"))));
                args.push(path(archive));
                one(args)
            }
            Kind::Tar => one(vec![text("-xf"), path(archive), text("-C"), path(out)]),
            Kind::Unzip => {
                // Git's unzip on Windows reads a backslash as an escape.
                let forward = |p: &Path| {
                    if cfg!(windows) {
                        OsString::from(p.to_string_lossy().replace('\\', "/"))
                    } else {
                        path(p)
                    }
                };
                match op {
                    Op::Extract => {
                        one(vec![text("-q"), forward(archive), text("-d"), forward(out)])
                    }
                    Op::Test => one(vec![text("-tqq"), forward(archive)]),
                }
            }
            Kind::Unrar => match op {
                Op::Extract => {
                    let mut folder = path(out);
                    folder.push(std::path::MAIN_SEPARATOR_STR);
                    let mut args = vec![text("x"), text("-idq"), text("-y")];
                    args.extend(left_out.iter().map(|name| text(&format!("-x{name}"))));
                    args.extend([path(archive), folder]);
                    one(args)
                }
                Op::Test => one(vec![text("t"), text("-idq"), path(archive)]),
            },
        }
    }
}
