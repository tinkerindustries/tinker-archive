//! Turning the archive arguments into files, before any work starts.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use tinker_archive_core::{Error, ErrorKind, IoOp};

use crate::args::{Action, Options};
use crate::report::{Problem, exit};
use crate::text::{hint_quoted, hint_word, safe_os};

/// An archive to work on.
pub struct Input {
    /// As typed, or as a wildcard expanded it.
    pub shown: OsString,
    /// `None` for stdin.
    pub path: Option<PathBuf>,
}

/// An argument that names no archive.
pub struct Missing {
    pub shown: OsString,
    pub problem: Problem,
}

/// Looks up every argument. If any is wrong, gives all the wrong ones.
pub fn resolve(options: &Options) -> Result<Vec<Input>, Vec<Missing>> {
    let mut inputs = Vec::new();
    let mut missing = Vec::new();
    for (position, word) in options.archives.iter().enumerate() {
        if word == "-" {
            inputs.push(Input {
                shown: "stdin".into(),
                path: None,
            });
            continue;
        }
        // Windows shells leave wildcards to the program.
        if cfg!(windows)
            && let Some(found) = expand(word)
        {
            if found.is_empty() {
                missing.push(Missing {
                    shown: word.clone(),
                    problem: Problem::new(
                        ErrorKind::NotFound,
                        "no files match",
                        None,
                        exit::UNREADABLE,
                    ),
                });
            }
            inputs.extend(found.into_iter().map(|path| Input {
                shown: path.as_os_str().to_owned(),
                path: Some(path),
            }));
            continue;
        }
        let error = match fs::metadata(word) {
            Ok(metadata) if metadata.is_dir() => Error::IsDirectory,
            Ok(_) => {
                inputs.push(Input {
                    shown: word.clone(),
                    path: Some(word.into()),
                });
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Error::NotFound,
            Err(e) => Error::io(IoOp::Read, word, e),
        };
        let mut problem = Problem::of(&error, true);
        let habit = habit(options, position, word);
        let only_this = habit.as_ref().is_some_and(|_| position == 0);
        if let Some(hint) = habit {
            problem.hint = Some(hint);
        }
        let wrong = Missing {
            shown: word.clone(),
            problem,
        };
        if only_this {
            // The other words were not meant as archives at all.
            return Err(vec![wrong]);
        }
        missing.push(wrong);
    }
    if missing.is_empty() {
        Ok(inputs)
    } else {
        Err(missing)
    }
}

/// What the user probably meant by a word that names no archive.
fn habit(options: &Options, position: usize, word: &OsStr) -> Option<String> {
    let text = word.to_str()?;
    let command = options.action.letter();
    if position == 0 {
        if !options.implicit {
            return None;
        }
        let rest = || match options.archives.get(1..) {
            Some(rest) if !rest.is_empty() => rest
                .iter()
                .map(|word| hint_word(word))
                .collect::<Vec<_>>()
                .join(" "),
            _ => "ARCHIVE".to_owned(),
        };
        return match text {
            "e" => Some(format!("to extract: tka x {}", rest())),
            "p" => Some(format!("to write files to the screen: tka x {} -O", rest())),
            "c" | "a" => Some("tka only extracts. Use another tool to create archives".to_owned()),
            "x" | "extract" | "l" | "list" | "t" | "test" => {
                let mut words = options.typed.clone();
                let at = words.iter().position(|w| w == word)?;
                words.remove(at);
                let words: Vec<String> = words.iter().map(|w| hint_word(w)).collect();
                Some(format!(
                    "the command goes first: tka {text} {}",
                    words.join(" ")
                ))
            }
            _ => None,
        };
    }
    let first = hint_word(options.archives.first()?);
    if options.action == Action::Extract
        && (text.ends_with(std::path::is_separator) || Path::new(word).is_dir())
    {
        return Some(format!(
            "to choose the output folder: tka x {first} -o {}",
            hint_word(word)
        ));
    }
    // A name that looks like an archive is more likely a mistyped one.
    let lower = text.to_ascii_lowercase();
    let archive = [".zip", ".7z", ".rar", ".tar", ".gz", ".tgz"]
        .iter()
        .any(|suffix| lower.ends_with(suffix));
    (!archive && !Path::new(word).exists()).then(|| {
        format!(
            "to extract only that entry: tka {command} {first} -i {}",
            hint_quoted(word)
        )
    })
}

/// Whether `name` matches a wildcard of `*` and `?`, ignoring case.
fn wildcard(pattern: &str, name: &str) -> bool {
    let fold = |text: &str| text.to_lowercase().chars().collect::<Vec<_>>();
    let (pattern, name) = (fold(pattern), fold(name));
    let (mut p, mut n) = (0, 0);
    // Where to go back to: the last `*` and what it has taken so far.
    let mut star = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => {
                let Some((at, taken)) = star else {
                    return false;
                };
                star = Some((at, taken + 1));
                p = at + 1;
                n = taken + 1;
            }
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// The files a wildcard in the last component stands for, or `None` if `word`
/// has none there.
fn expand(word: &OsStr) -> Option<Vec<PathBuf>> {
    let text = word.to_str()?;
    let split = text.rfind(['/', '\\', ':']).map_or(0, |at| at + 1);
    let (folder, pattern) = text.split_at(split);
    if !pattern.contains(['*', '?']) {
        return None;
    }
    let listed = fs::read_dir(if folder.is_empty() { "." } else { folder });
    let mut names: Vec<String> = listed
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| wildcard(pattern, name))
        .filter(|name| Path::new(&format!("{folder}{name}")).is_file())
        .collect();
    names.sort_by_key(|name| (name.to_lowercase(), name.clone()));
    Some(
        names
            .into_iter()
            .map(|name| format!("{folder}{name}").into())
            .collect(),
    )
}

/// The name of an input as messages show it.
pub fn shown(input: &Input) -> String {
    safe_os(&input.shown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_take_stars_and_question_marks_only() {
        for (pattern, name) in [
            ("*.zip", "A.ZIP"),
            ("a?.tar", "ab.tar"),
            ("*", "anything"),
            ("a*b*c", "aXXbYYc"),
            ("[1].zip", "[1].zip"),
        ] {
            assert!(wildcard(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [
            ("*.zip", "a.zipx"),
            ("a?.tar", "a.tar"),
            ("[1].zip", "1.zip"),
        ] {
            assert!(!wildcard(pattern, name), "{pattern} {name}");
        }
    }
}
