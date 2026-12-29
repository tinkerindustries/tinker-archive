//! The command line: the grammar, the options and the usage errors.

use std::error::Error as _;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use clap::builder::ValueParser;
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Arg, ArgAction, ArgMatches, Command, ValueHint, value_parser};
use clap_complete::Shell;

use crate::help;
use crate::text::{hint_word, parse_size, safe};

/// What to do with the archives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Extract,
    List,
    Test,
}

impl Action {
    /// As JSON has it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Extract => "extract",
            Self::List => "list",
            Self::Test => "test",
        }
    }

    /// As it is typed.
    pub fn letter(self) -> &'static str {
        match self {
            Self::Extract => "x",
            Self::List => "l",
            Self::Test => "t",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Ask,
    Fail,
    Skip,
    Replace,
    Rename,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorWhen {
    Auto,
    Always,
    Never,
}

/// A command line that asks for work.
#[derive(Debug)]
pub struct Options {
    pub action: Action,
    /// As typed.
    pub archives: Vec<OsString>,
    /// Whether the command word was left out.
    pub implicit: bool,
    /// Everything after the program's name.
    pub typed: Vec<OsString>,
    pub output: Option<PathBuf>,
    pub folder: Folder,
    pub strip: usize,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub ignore_case: bool,
    pub overwrite: Mode,
    pub stdout: bool,
    pub names: bool,
    pub password_file: Option<PathBuf>,
    pub password_stdin: bool,
    pub max_size: Option<u64>,
    pub max_ratio: Option<u64>,
    pub max_entries: Option<u64>,
    pub max_memory: Option<u64>,
    pub threads: Option<usize>,
    pub json: bool,
    pub verbose: bool,
    pub quiet: bool,
    /// Whether questions may be asked.
    pub interactive: bool,
    pub color: ColorWhen,
}

#[derive(Debug)]
pub enum Parsed {
    Run(Box<Options>),
    /// Help or the version.
    Print {
        text: String,
        to_stderr: bool,
        code: u8,
    },
    Completions(Shell),
}

/// A command line that is wrong: nothing is done.
#[derive(Debug, PartialEq, Eq)]
pub struct Usage {
    pub message: String,
    pub hint: Option<String>,
}

fn usage(message: impl Into<String>) -> Usage {
    Usage {
        message: message.into(),
        hint: None,
    }
}

fn hinted(message: impl Into<String>, hint: impl Into<String>) -> Usage {
    Usage {
        message: message.into(),
        hint: Some(hint.into()),
    }
}

/// What the command line needs to know about the terminal.
#[derive(Clone, Copy, Debug, Default)]
pub struct Terminal {
    /// Stdin is one, so there is no archive or list to read from it.
    pub stdin: bool,
    /// Questions can be asked: stdin and stderr are both a real console.
    pub ask: bool,
}

const WORDS: [&str; 12] = [
    "x",
    "extract",
    "l",
    "list",
    "t",
    "test",
    "completions",
    "help",
    "-h",
    "--help",
    "-V",
    "--version",
];

pub fn parse(typed: Vec<OsString>, terminal: Terminal) -> Result<Parsed, Usage> {
    let Some(first) = typed.first() else {
        return Ok(Parsed::Print {
            text: help::TOP.to_owned(),
            to_stderr: true,
            code: 2,
        });
    };
    no_password_on_the_command_line(&typed)?;
    if cfg!(windows) {
        no_quote_in_a_path(&typed)?;
    }
    not_tar_letters(&typed)?;

    let implicit = !first.to_str().is_some_and(|word| WORDS.contains(&word));
    let mut full = vec![OsString::from("tka")];
    if implicit {
        full.push("x".into());
    }
    full.extend(typed.iter().cloned());
    let word = if implicit {
        "x".to_owned()
    } else {
        first.to_string_lossy().into_owned()
    };

    let matches = match command().try_get_matches_from(full) {
        Ok(matches) => matches,
        Err(error) => return from_clap(&error, &word, terminal),
    };
    let Some((name, matches)) = matches.subcommand() else {
        return Err(usage("no command given"));
    };
    match name {
        "completions" => match matches.get_one::<Shell>("shell") {
            Some(&shell) => Ok(Parsed::Completions(shell)),
            None => Err(usage("no shell given")),
        },
        "help" => help_for(matches.get_one::<String>("command").map(String::as_str)),
        "x" => options(Action::Extract, matches, implicit, typed, terminal),
        "l" => options(Action::List, matches, implicit, typed, terminal),
        _ => options(Action::Test, matches, implicit, typed, terminal),
    }
}

fn help_for(command: Option<&str>) -> Result<Parsed, Usage> {
    let text = match command {
        None | Some("help") => help::TOP,
        Some("x" | "extract") => help::EXTRACT,
        Some("l" | "list") => help::LIST,
        Some("t" | "test") => help::TEST,
        Some("completions") => help::COMPLETIONS,
        Some(other) => {
            return Err(hinted(
                format!("there is no command {}", safe(other)),
                "for the commands: tka --help",
            ));
        }
    };
    Ok(Parsed::Print {
        text: text.to_owned(),
        to_stderr: false,
        code: 0,
    })
}

/// A password in an argument would be seen by other processes and kept in the
/// shell's history. The message never repeats what was typed.
fn no_password_on_the_command_line(typed: &[OsString]) -> Result<(), Usage> {
    for argument in typed.iter().take_while(|a| *a != "--") {
        let bytes = argument.as_encoded_bytes();
        let option = if bytes == b"--password" || bytes.starts_with(b"--password=") {
            "--password"
        } else if bytes.starts_with(b"-p") {
            "-p"
        } else {
            continue;
        };
        return Err(hinted(
            format!("unknown option {option}"),
            "passwords are not accepted on the command line. Use --password-file or \
             --password-stdin",
        ));
    }
    Ok(())
}

/// Windows names cannot hold `"`: one here is a closing quote that a backslash
/// before it turned into part of the argument.
fn no_quote_in_a_path(typed: &[OsString]) -> Result<(), Usage> {
    let mut pattern_next = false;
    for argument in typed {
        let text = argument.to_string_lossy();
        let is_pattern = std::mem::take(&mut pattern_next)
            || ["-i", "-e", "--include", "--exclude"]
                .iter()
                .any(|option| text.starts_with(option));
        pattern_next = matches!(&*text, "-i" | "-e" | "--include" | "--exclude");
        if !is_pattern && text.contains('"') {
            return Err(hinted(
                "a path cannot contain \"",
                "remove the \\ before the closing quote",
            ));
        }
    }
    Ok(())
}

/// `tka xf a.tgz`: letters as tar takes them.
fn not_tar_letters(typed: &[OsString]) -> Result<(), Usage> {
    let Some((first, rest)) = typed.split_first() else {
        return Ok(());
    };
    let Some(text) = first.to_str() else {
        return Ok(());
    };
    let letters = text.strip_prefix('-').unwrap_or(text);
    let tar_like = letters.len() >= 2
        && letters.chars().all(|c| "xtcvzjJfpkO".contains(c))
        && letters.chars().any(|c| "xtc".contains(c));
    if !tar_like || Path::new(first).exists() {
        return Ok(());
    }
    let rest: Vec<String> = rest.iter().map(|word| hint_word(word)).collect();
    let rest = if rest.is_empty() {
        "ARCHIVE".to_owned()
    } else {
        rest.join(" ")
    };
    let hint = if letters.contains('c') {
        "tka only extracts. Use another tool to create archives".to_owned()
    } else if letters.contains('t') {
        format!("to list an archive: tka l {rest}")
    } else {
        format!("no letters needed: tka x {rest}")
    };
    Err(hinted(format!("{} is not a command", safe(text)), hint))
}

fn flag(id: &'static str, long: &'static str) -> Arg {
    Arg::new(id)
        .long(long)
        .action(ArgAction::SetTrue)
        .overrides_with(id)
}

fn value(id: &'static str, long: &'static str, name: &'static str) -> Arg {
    Arg::new(id)
        .long(long)
        .value_name(name)
        .action(ArgAction::Set)
}

fn size(text: &str) -> Result<u64, String> {
    parse_size(text).ok_or_else(|| "a size is a number such as 500MB or 2GiB".to_owned())
}

fn size_or_none(text: &str) -> Result<Option<u64>, String> {
    match text {
        "none" => Ok(None),
        _ => size(text).map(Some).map_err(|why| why + ", or none"),
    }
}

fn number_or_none(text: &str) -> Result<Option<u64>, String> {
    match text {
        "none" => Ok(None),
        _ => text
            .parse()
            .map(Some)
            .map_err(|_| "it takes a whole number or none".to_owned()),
    }
}

fn thread_count(text: &str) -> Result<usize, String> {
    match text.parse() {
        Ok(threads) if threads > 0 => Ok(threads),
        _ => Err("it takes a number, 1 or more".to_owned()),
    }
}

fn whole_number(text: &str) -> Result<usize, String> {
    text.parse()
        .map_err(|_| "it takes a whole number".to_owned())
}

fn archives() -> Arg {
    Arg::new("archives")
        .value_name("ARCHIVE")
        .num_args(1..)
        .action(ArgAction::Append)
        .value_parser(value_parser!(OsString))
        .value_hint(ValueHint::FilePath)
}

/// The options that `x`, `l` and `t` share.
fn shared(command: Command) -> Command {
    let pattern = |id, long, short| {
        value(id, long, "PATTERN")
            .short(short)
            .action(ArgAction::Append)
    };
    command.args([
        pattern("include", "include", 'i'),
        pattern("exclude", "exclude", 'e'),
        flag("ignore_case", "ignore-case"),
        value("password_file", "password-file", "FILE")
            .value_parser(value_parser!(PathBuf))
            .value_hint(ValueHint::FilePath),
        flag("password_stdin", "password-stdin"),
        value("max_size", "max-size", "SIZE").value_parser(ValueParser::new(size_or_none)),
        value("max_ratio", "max-ratio", "N").value_parser(ValueParser::new(number_or_none)),
        value("max_entries", "max-entries", "N").value_parser(ValueParser::new(number_or_none)),
        value("max_memory", "max-memory", "SIZE").value_parser(ValueParser::new(size)),
        flag("json", "json"),
        flag("no_input", "no-input"),
        value("color", "color", "WHEN").value_parser(["auto", "always", "never"]),
    ])
}

fn extract_options() -> Vec<Arg> {
    vec![
        value("output", "output", "DIR")
            .short('o')
            .short_alias('C')
            .short_alias('d')
            .value_parser(value_parser!(PathBuf))
            .value_hint(ValueHint::DirPath),
        value("folder", "folder", "WHEN").value_parser(["auto", "always", "never"]),
        value("strip", "strip-components", "N").value_parser(ValueParser::new(whole_number)),
        value("overwrite", "overwrite", "MODE")
            .value_parser(["ask", "fail", "skip", "replace", "rename"]),
        flag("yes", "yes").short('y'),
        flag("stdout", "stdout").short('O'),
        value("threads", "threads", "N").value_parser(ValueParser::new(thread_count)),
        flag("verbose", "verbose").short('v'),
        flag("quiet", "quiet").short('q'),
    ]
}

/// The whole command line as clap knows it.
pub fn command() -> Command {
    let extract = shared(Command::new("x").visible_alias("extract"))
        .args(extract_options())
        .arg(archives().required(true))
        .override_help(help::EXTRACT);
    let list = shared(Command::new("l").visible_alias("list"))
        .args([
            flag("verbose", "verbose").short('v'),
            flag("names", "names").short('1'),
        ])
        .arg(archives().required(true))
        .override_help(help::LIST);
    let test = shared(Command::new("t").visible_alias("test"))
        .args([
            value("threads", "threads", "N").value_parser(ValueParser::new(thread_count)),
            flag("verbose", "verbose").short('v'),
            flag("quiet", "quiet").short('q'),
        ])
        .arg(archives().required(true))
        .override_help(help::TEST);
    let completions = Command::new("completions")
        .arg(
            Arg::new("shell")
                .value_name("SHELL")
                .required(true)
                .value_parser(value_parser!(Shell)),
        )
        .override_help(help::COMPLETIONS);
    Command::new("tka")
        .version(env!("CARGO_PKG_VERSION"))
        .override_help(help::TOP)
        .disable_help_subcommand(true)
        .subcommand(extract)
        .subcommand(list)
        .subcommand(test)
        .subcommand(completions)
        .subcommand(Command::new("help").arg(Arg::new("command").value_name("COMMAND")))
}

/// [`command`] with the options of `x` at the top too, since `x` may be left
/// out: what completion scripts are made from.
pub fn completion_command() -> Command {
    shared(command()).args(extract_options()).arg(archives())
}

/// `--name <VALUE>` as `--name`.
fn option_name(shown: &str) -> &str {
    shown.split([' ', '=']).next().unwrap_or(shown)
}

fn from_clap(error: &clap::Error, word: &str, terminal: Terminal) -> Result<Parsed, Usage> {
    let text_of = |kind| match error.get(kind) {
        Some(ContextValue::String(text)) => Some(text.clone()),
        Some(ContextValue::Strings(texts)) => texts.first().cloned(),
        _ => None,
    };
    let argument = text_of(ContextKind::InvalidArg).unwrap_or_default();
    let name = safe(option_name(&argument));
    let for_all = format!("for all options: tka {word} --help");
    Err(match error.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
            let mut text = error.render().to_string();
            text.truncate(text.trim_end().len());
            text.push('\n');
            return Ok(Parsed::Print {
                text,
                to_stderr: false,
                code: 0,
            });
        }
        ErrorKind::UnknownArgument if argument.starts_with('-') => {
            let hint = match text_of(ContextKind::SuggestedArg) {
                Some(close) => format!(
                    "did you mean {}? For all options: tka {word} --help",
                    option_name(&close)
                ),
                None => for_all,
            };
            hinted(format!("unknown option {name}"), hint)
        }
        ErrorKind::UnknownArgument => {
            hinted(format!("unexpected argument {}", safe(&argument)), for_all)
        }
        ErrorKind::MissingRequiredArgument if argument.contains("SHELL") => hinted(
            "no shell given",
            "the shells are bash, zsh, fish, powershell and elvish",
        ),
        ErrorKind::MissingRequiredArgument => {
            let hint = if terminal.stdin {
                for_all
            } else {
                let command = if matches!(word, "x" | "extract") {
                    "tka -".to_owned()
                } else {
                    format!("tka {word} -")
                };
                format!("to read the archive from stdin: {command}")
            };
            hinted("no archive given", hint)
        }
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
            let value = text_of(ContextKind::InvalidValue).unwrap_or_default();
            if value.is_empty() {
                hinted(format!("{name} needs a value"), for_all)
            } else {
                let why = error.source().map_or_else(
                    || match error.get(ContextKind::ValidValue) {
                        Some(ContextValue::Strings(valid)) => {
                            format!("it takes {}", one_of(valid))
                        }
                        _ => "see --help".to_owned(),
                    },
                    ToString::to_string,
                );
                hinted(
                    format!("invalid value {} for {name}: {why}", safe(&value)),
                    for_all,
                )
            }
        }
        ErrorKind::ArgumentConflict => {
            hinted(format!("{name} cannot be given more than once"), for_all)
        }
        ErrorKind::NoEquals | ErrorKind::TooFewValues | ErrorKind::WrongNumberOfValues => {
            hinted(format!("{name} needs a value"), for_all)
        }
        _ => hinted("the command line is wrong", for_all),
    })
}

fn one_of(values: &[String]) -> String {
    match values.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => values.join(""),
    }
}

fn options(
    action: Action,
    matches: &ArgMatches,
    implicit: bool,
    typed: Vec<OsString>,
    terminal: Terminal,
) -> Result<Parsed, Usage> {
    // Not every command has every option.
    let has = |id| matches.try_get_one::<bool>(id).ok().flatten() == Some(&true);
    let text = |id| matches.try_get_one::<String>(id).ok().flatten().cloned();
    let path = |id| matches.try_get_one::<PathBuf>(id).ok().flatten().cloned();
    let number = |id| matches.try_get_one::<usize>(id).ok().flatten().copied();
    let limit = |id| matches.get_one::<Option<u64>>(id).copied();
    let all = |id| -> Vec<String> {
        matches
            .get_many::<String>(id)
            .map(|values| values.cloned().collect())
            .unwrap_or_default()
    };
    let archives: Vec<OsString> = matches
        .get_many::<OsString>("archives")
        .map(|values| values.cloned().collect())
        .unwrap_or_default();

    let (json, verbose, quiet) = (has("json"), has("verbose"), has("quiet"));
    let (names, yes, stdout) = (has("names"), has("yes"), has("stdout"));
    let password_stdin = has("password_stdin");
    let password_file = path("password_file");
    let overwrite = text("overwrite").map(|mode| match mode.as_str() {
        "ask" => Mode::Ask,
        "skip" => Mode::Skip,
        "replace" => Mode::Replace,
        "rename" => Mode::Rename,
        _ => Mode::Fail,
    });
    let folder = text("folder").map(|when| match when.as_str() {
        "always" => Folder::Always,
        "never" => Folder::Never,
        _ => Folder::Auto,
    });
    let output = path("output");
    let strip = number("strip");

    let conflict = |a: &str, b: &str| Err(usage(format!("{a} cannot be used with {b}")));
    if yes && overwrite.is_some() {
        return conflict("-y", "--overwrite");
    }
    if quiet && verbose {
        return conflict("-q", "-v");
    }
    if names && verbose {
        return conflict("-1", "-v");
    }
    if names && json {
        return conflict("-1", "--json");
    }
    if password_file.is_some() && password_stdin {
        return conflict("--password-file", "--password-stdin");
    }
    if stdout {
        for (given, other) in [
            (output.is_some(), "-o"),
            (folder.is_some(), "--folder"),
            (strip.is_some(), "--strip-components"),
            (overwrite.is_some(), "--overwrite"),
            (yes, "-y"),
            (json, "--json"),
            (verbose, "-v"),
        ] {
            if given {
                return conflict("-O", other);
            }
        }
    }

    let interactive = terminal.ask && !json && !has("no_input");
    if overwrite == Some(Mode::Ask) && !interactive {
        return Err(hinted(
            "--overwrite ask needs a terminal to ask on",
            "choose fail, skip, replace or rename",
        ));
    }
    let stdin = archives.iter().any(|a| a == OsStr::new("-"));
    if stdin {
        if archives.len() > 1 {
            return Err(usage("- cannot be used with other archives"));
        }
        if password_stdin {
            return Err(hinted(
                "- and --password-stdin cannot both read stdin",
                "use --password-file",
            ));
        }
        if terminal.stdin {
            return Err(hinted(
                "stdin is a terminal",
                "pipe the archive into tka, or name its file",
            ));
        }
        if matches!(folder, Some(Folder::Auto | Folder::Always)) {
            return Err(hinted(
                "there is no name for a folder when reading stdin",
                "choose the folder with -o DIR",
            ));
        }
    }
    if password_stdin && terminal.stdin {
        return Err(hinted(
            "--password-stdin needs stdin to be a pipe or a file",
            "run without it to be asked",
        ));
    }

    let folder = folder.unwrap_or(if output.is_some() || stdin {
        Folder::Never
    } else {
        Folder::Auto
    });
    let overwrite = if yes {
        Mode::Replace
    } else {
        overwrite.unwrap_or(if interactive { Mode::Ask } else { Mode::Fail })
    };
    let color = match text("color").as_deref() {
        Some("always") => ColorWhen::Always,
        Some("never") => ColorWhen::Never,
        _ => ColorWhen::Auto,
    };
    Ok(Parsed::Run(Box::new(Options {
        action,
        archives,
        implicit,
        typed,
        output,
        folder,
        strip: strip.unwrap_or(0),
        include: all("include"),
        exclude: all("exclude"),
        ignore_case: has("ignore_case"),
        overwrite,
        stdout,
        names,
        password_file,
        password_stdin,
        max_size: limit("max_size").unwrap_or(None),
        max_ratio: limit("max_ratio").unwrap_or(Some(1000)),
        max_entries: limit("max_entries").unwrap_or(Some(5_000_000)),
        max_memory: matches.get_one::<u64>("max_memory").copied(),
        threads: number("threads"),
        json,
        verbose,
        quiet,
        interactive,
        color,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIPED: Terminal = Terminal {
        stdin: false,
        ask: false,
    };
    const TTY: Terminal = Terminal {
        stdin: true,
        ask: true,
    };

    fn run(line: &str, terminal: Terminal) -> Options {
        let typed = line.split(' ').map(OsString::from).collect();
        match parse(typed, terminal) {
            Ok(Parsed::Run(options)) => *options,
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn the_command_is_inserted_when_left_out() {
        let options = run("-o out a.zip b.zip -y", PIPED);
        assert_eq!(options.action, Action::Extract);
        assert_eq!(options.archives, ["a.zip", "b.zip"]);
        assert_eq!(options.output, Some("out".into()));
        assert_eq!(options.folder, Folder::Never);
        assert_eq!(options.overwrite, Mode::Replace);
        assert_eq!(run("l a.zip", PIPED).action, Action::List);
        assert_eq!(run("x l", PIPED).archives, ["l"]);
        assert_eq!(run("-- -l", PIPED).archives, ["-l"]);
    }

    #[test]
    fn habits_from_other_tools_just_work() {
        for line in ["x a.zip -oout -y", "a.zip -d out", "x a.tgz -C out"] {
            assert_eq!(run(line, PIPED).output, Some("out".into()), "{line}");
        }
    }

    #[test]
    fn a_terminal_changes_only_what_is_asked() {
        assert_eq!(run("a.zip", PIPED).overwrite, Mode::Fail);
        assert_eq!(run("a.zip", TTY).overwrite, Mode::Ask);
        assert_eq!(run("a.zip --no-input", TTY).overwrite, Mode::Fail);
        assert!(!run("a.zip --no-input", TTY).interactive);
        assert!(!run("a.zip --json", TTY).interactive);
        assert_eq!(run("a.zip --overwrite ask", TTY).overwrite, Mode::Ask);
    }

    #[test]
    fn limits_and_their_defaults() {
        let options = run("a.zip", PIPED);
        assert_eq!(
            (options.max_size, options.max_ratio, options.max_entries),
            (None, Some(1000), Some(5_000_000))
        );
        let options = run(
            "a.zip --max-size 2KiB --max-ratio none --max-entries 3",
            PIPED,
        );
        assert_eq!(
            (options.max_size, options.max_ratio, options.max_entries),
            (Some(2048), None, Some(3))
        );
    }

    #[test]
    fn row16_stdin_rules_need_to_know_the_terminal() {
        for (line, terminal) in [
            ("-", TTY),
            ("a.zip --password-stdin", TTY),
            ("--overwrite ask a.zip", PIPED),
        ] {
            let typed = line.split(' ').map(OsString::from).collect();
            assert!(parse(typed, terminal).is_err(), "{line}");
        }
    }

    #[test]
    fn row50_the_parser_is_consistent() {
        command().debug_assert();
        completion_command().debug_assert();
    }

    /// The options a help text lists: the lines that start with a dash.
    fn listed(help: &str) -> Vec<String> {
        help.lines()
            .filter(|line| line.starts_with("  -") || line.starts_with("      --"))
            .filter_map(|line| {
                let long = line.split_whitespace().find(|w| w.starts_with("--"))?;
                Some(long.trim_start_matches('-').to_owned())
            })
            .collect()
    }

    #[test]
    fn row50_help_and_parser_have_the_same_options() {
        let command = command();
        let known = |name: &str| -> Vec<String> {
            let command = command.find_subcommand(name).unwrap();
            command
                .get_arguments()
                .filter_map(|a| a.get_long().map(str::to_owned))
                .collect()
        };
        for (name, text) in [
            ("x", help::EXTRACT),
            ("l", help::LIST),
            ("t", help::TEST),
            ("completions", help::COMPLETIONS),
        ] {
            let mut listed = listed(text);
            let mut known = known(name);
            // clap adds its own `--help`.
            known.push("help".to_owned());
            listed.sort();
            known.sort();
            known.dedup();
            assert_eq!(listed, known, "{name}");
        }
        // The top lists the common options of `x`, which may be left out.
        let mut anywhere = known("x");
        anywhere.extend(["help".to_owned(), "version".to_owned()]);
        for option in listed(help::TOP) {
            assert!(anywhere.contains(&option), "{option}");
        }
        for short in ["-h", "-V"] {
            assert!(help::TOP.contains(short));
        }
    }
}
