//! The man page, `tka(1)`, written when packaging by `cargo run -p tinker-archive-cli --example man`. It is not a
//! command of `tka`. The options and what they do come from the command line's own grammar and help texts; the sections
//! on patterns, exit codes, JSON and PowerShell are from `docs/design/cli.md`.

use clap::{Arg, Command};
use clap_mangen::Man;
use clap_mangen::roff::{Roff, bold, italic, roman};

use crate::{args, help};

/// An option as a help text lists it.
struct Listed {
    long: String,
    description: String,
}

/// The options of one help text, under its headings. A heading may carry a remark in brackets.
struct Group {
    heading: String,
    remark: Option<String>,
    options: Vec<Listed>,
}

/// Reads the options out of a help text: a heading ends with `:` and starts its line, an option is indented and starts
/// with `-`, and a line indented further goes on with the one before.
fn groups(text: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if indent == 0 {
            if let Some(title) = line.strip_suffix(':') {
                let (heading, remark) = match title.split_once(" (") {
                    Some((heading, remark)) => (heading, Some(remark.trim_end_matches(')'))),
                    None => (title, None),
                };
                groups.push(Group {
                    heading: heading.to_owned(),
                    remark: remark.map(str::to_owned),
                    options: Vec::new(),
                });
            }
            continue;
        }
        let Some(group) = groups.last_mut() else {
            continue;
        };
        if indent <= 6 && trimmed.starts_with('-') {
            let Some(long) = trimmed.split_whitespace().find(|w| w.starts_with("--")) else {
                continue;
            };
            // The description starts after the first run of spaces that is wider than one.
            let description = trimmed.split_once("  ").map_or("", |(_, d)| d.trim());
            group.options.push(Listed {
                long: long.trim_start_matches('-').to_owned(),
                description: description.to_owned(),
            });
        } else if indent > 6
            && let Some(option) = group.options.last_mut()
        {
            option.description.push(' ');
            option.description.push_str(trimmed);
        }
    }
    groups.retain(|g| !g.options.is_empty() && g.heading != "Patterns" && g.heading != "Examples");
    groups
}

/// The option `long` of `source`, described.
fn described(source: &Command, listed: &Listed, heading: &'static str) -> Option<Arg> {
    let arg = source
        .get_arguments()
        .find(|a| a.get_long() == Some(&listed.long))?;
    let mut arg = arg
        .clone()
        .help(listed.description.clone())
        .help_heading(heading);
    // The description names the values.
    if arg.get_action().takes_values() {
        arg = arg.hide_possible_values(true);
    }
    Some(arg)
}

/// The section `heading` with these options, as `clap_mangen` writes them.
fn options(source: &Command, listed: &[&Listed], heading: String) -> String {
    // clap keeps headings only as strings that live as long as the program, which this one does not for long.
    let heading: &'static str = heading.leak();
    let mut command = Command::new("tka").disable_help_flag(true);
    for one in listed {
        // `--help` is clap's own and is not among the arguments until it is built. One line in DESCRIPTION says it.
        if let Some(arg) = described(source, one, heading) {
            command = command.arg(arg);
        }
    }
    let mut out = Vec::new();
    Man::new(command)
        .render_options_section(&mut out)
        .expect("writing to memory");
    String::from_utf8(out).expect("clap_mangen writes UTF-8")
}

fn text(roff: &mut Roff, words: &str) {
    roff.text([roman(words)]);
}

fn section(roff: &mut Roff, title: &str) {
    roff.control("SH", [title]);
}

/// A list of terms, each with what it means.
fn terms(roff: &mut Roff, list: &[(&str, &str)]) {
    for (term, meaning) in list {
        roff.control("TP", []);
        roff.text([bold(*term)]);
        text(roff, meaning);
    }
}

/// Lines shown as they are.
fn literal<'a>(roff: &mut Roff, lines: impl IntoIterator<Item = &'a str>) {
    roff.control("PP", []);
    roff.control("RS", ["4"]);
    roff.control("nf", []);
    for line in lines {
        text(roff, line);
    }
    roff.control("fi", []);
    roff.control("RE", []);
}

/// The lines under `Examples:` in a help text.
fn examples(help: &str) -> impl Iterator<Item = &str> {
    help.lines()
        .skip_while(|line| *line != "Examples:")
        .skip(1)
        .take_while(|line| line.starts_with("  "))
        .map(str::trim)
}

/// What the page says of an example about which its help text says nothing.
const UNSAID: &[(&str, &str)] = &[
    (
        "tka x backup.tar.gz -o restore --strip-components 1",
        "Extract into restore, dropping the first folder of every path",
    ),
    (
        r#"tka x photos.zip -i "2024" -e "*.raw""#,
        "Extract what is in the folder 2024, except the .raw files",
    ),
    (
        r#"tka x logs.zip -O -i "/app.log" | grep error"#,
        "Search one file without writing it to disk",
    ),
    (
        "curl -L https://example.com/a.tar.gz | tka x - -o a",
        "Extract a download as it arrives",
    ),
    (r#"tka l photos.zip -i "*.jpg""#, "List only the .jpg files"),
    (
        "tka l -1 backup.tar.gz | grep conf",
        "Search the names in an archive",
    ),
];

/// The examples of the help texts, each command once, with what it does.
fn every_example() -> Vec<(&'static str, &'static str)> {
    let mut all: Vec<(&str, &str)> = Vec::new();
    for line in [help::TOP, help::EXTRACT, help::LIST]
        .into_iter()
        .flat_map(examples)
    {
        let (command, said) = line.split_once("  ").unwrap_or((line, ""));
        if all.iter().any(|&(there, _)| there == command) {
            continue;
        }
        let said = match said.trim() {
            "" => UNSAID
                .iter()
                .find(|(unsaid, _)| *unsaid == command)
                .map(|(_, said)| *said)
                .expect("every example says what it does"),
            said => said,
        };
        all.push((command, said));
    }
    all
}

fn opening() -> String {
    let mut out = Vec::new();
    let command = Command::new("tka")
        .version(env!("CARGO_PKG_VERSION"))
        .about("extract ZIP, tar, gzip, 7z and RAR archives");
    let man = Man::new(command).title("TKA").manual("Tinker Archive");
    man.render_title(&mut out).expect("writing to memory");
    man.render_name_section(&mut out)
        .expect("writing to memory");

    let mut roff = Roff::new();
    section(&mut roff, "SYNOPSIS");
    literal(
        &mut roff,
        [
            "tka [OPTIONS] ARCHIVE...",
            "tka x|extract [OPTIONS] ARCHIVE...",
            "tka l|list [OPTIONS] ARCHIVE...",
            "tka t|test [OPTIONS] ARCHIVE...",
            "tka completions SHELL",
            "tka help [COMMAND]",
        ],
    );
    section(&mut roff, "DESCRIPTION");
    text(
        &mut roff,
        "tka takes files out of ZIP, tar, gzip, 7z and RAR archives, lists them and tests them. It does not create \
         archives. An archive is recognised by its content, not by its name. An archive with more than one item at the \
         top gets a folder of its own.",
    );
    roff.control("PP", []);
    text(
        &mut roff,
        "The command, if there is one, is the first argument. Without one, tka extracts. After it, options and archives \
         may come in any order, and -- ends the options. ARCHIVE is a file, or - to read a tar or gzip archive from \
         standard input. Several archives are handled one after another, each on its own.",
    );
    terms(
        &mut roff,
        &[
            ("x, extract", "Extract archives."),
            ("l, list", "Show what is inside."),
            ("t, test", "Check archives for damage without extracting."),
            (
                "completions SHELL",
                "Print a completion script for bash, zsh, fish, powershell or elvish.",
            ),
            (
                "help [COMMAND], -h, --help",
                "Show help, for tka or for a command.",
            ),
            ("-V, --version", "Show the version."),
        ],
    );
    roff.control("PP", []);
    text(
        &mut roff,
        "A password is asked for when one is needed and tka runs in a terminal. There is no option that takes a \
         password, so that none is seen by other processes or kept by the shell.",
    );
    roff.to_writer(&mut out).expect("writing to memory");
    String::from_utf8(out).expect("roff is UTF-8")
}

/// The options: those of `x` in full, and for `l` and `t` what is different.
fn every_option() -> String {
    let command = args::command();
    let subcommand = |name| command.find_subcommand(name).expect("a command of tka");
    let extract = groups(help::EXTRACT);
    let mut out = String::new();
    for group in &extract {
        let listed: Vec<&Listed> = group.options.iter().collect();
        // `Passwords` reads as `PASSWORD OPTIONS`, and `Limits` as `LIMIT OPTIONS`.
        let heading = group.heading.trim_end_matches('s');
        out += &options(subcommand("x"), &listed, format!("{heading} options"));
        // When a password is asked for is said once, under DESCRIPTION.
        if let Some(remark) = group
            .remark
            .as_ref()
            .filter(|_| group.heading != "Passwords")
        {
            let mut roff = Roff::new();
            roff.control("PP", []);
            let mut remark = remark.clone();
            if let Some(first) = remark.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            text(&mut roff, &format!("{remark}."));
            out += &roff.render();
        }
    }

    for (name, title, help) in [("l", "Listing", help::LIST), ("t", "Testing", help::TEST)] {
        let theirs = groups(help);
        let all = theirs.iter().flat_map(|g| &g.options);
        let (shared, own): (Vec<&Listed>, Vec<&Listed>) =
            all.filter(|o| o.long != "help").partition(|one| {
                extract
                    .iter()
                    .flat_map(|g| &g.options)
                    .any(|x| x.long == one.long && x.description == one.description)
            });
        let heading = format!("{title} options");
        if own.is_empty() {
            let mut roff = Roff::new();
            section(&mut roff, &heading.to_uppercase());
            out += &roff.render();
        } else {
            out += &options(subcommand(name), &own, heading);
        }
        let shared: Vec<String> = shared.iter().map(|o| format!("--{}", o.long)).collect();
        let mut roff = Roff::new();
        roff.control("PP", []);
        text(
            &mut roff,
            &format!(
                "tka {name} also takes these, which mean what they do above: {}.",
                shared.join(", ")
            ),
        );
        out += &roff.render();
    }
    out
}

fn closing() -> String {
    let mut roff = Roff::new();

    section(&mut roff, "SIZES");
    text(
        &mut roff,
        "SIZE is a number, optionally with a fraction and a unit: B, K or KB, MB, GB and TB are powers of 1000; KiB, \
         MiB, GiB and TiB are powers of 1024. Case does not matter.",
    );

    section(&mut roff, "PATTERNS");
    text(
        &mut roff,
        "-i and -e each take one pattern and may be repeated. An entry is chosen if it matches any -i, or there is \
         none, and no -e. Patterns are matched against the entry's path in the archive, before --strip-components, \
         with / between folders.",
    );
    terms(
        &mut roff,
        &[
            ("*", "Any characters except /."),
            ("**", "Any characters including /."),
            ("?", "One character except /."),
            (
                "[abc], [a-z], [!a]",
                "One character in, or not in, the set.",
            ),
            (
                "*.txt",
                "A pattern without a / matches the last part of a path, at any depth.",
            ),
            (
                "docs/*.txt",
                "A pattern with a / matches the whole path from the top.",
            ),
            ("/README.md", "A leading / holds a single name to the top."),
            (
                "docs",
                "A pattern that matches a folder takes everything inside it too.",
            ),
        ],
    );
    roff.control("PP", []);
    text(
        &mut roff,
        "**/ also matches nothing, and a trailing / is ignored. A pattern that is an entry's path, character for \
         character, always matches it. There is no escape character: [*] matches a star. On Windows \\ means /. \
         Matching minds case unless --ignore-case is given. A -i pattern that matches nothing is an error. Put patterns \
         in quotes, so that the shell leaves them alone.",
    );

    section(&mut roff, "EXIT STATUS");
    terms(
        &mut roff,
        &[
            (
                "0",
                "Everything asked for was done. Skipping on request counts as done.",
            ),
            ("1", "Finished, but some entries failed or were refused."),
            ("2", "The command line is wrong. Nothing was done."),
            (
                "3",
                "An archive could not be read to its end, or the output folder could not be used.",
            ),
            ("4", "A password is missing or wrong."),
            ("5", "A safety limit stopped an archive."),
            ("130", "Interrupted by Ctrl+C, or q at a question."),
        ],
    );
    roff.control("PP", []);
    text(&mut roff, "If several apply, the highest wins.");

    json(&mut roff);
    powershell(&mut roff);

    section(&mut roff, "EXAMPLES");
    terms(&mut roff, &every_example());
    roff.render()
}

fn json(roff: &mut Roff) {
    section(roff, "JSON OUTPUT");
    text(
        roff,
        "--json works with x, l and t. It writes one JSON object to a line on standard output, for one archive or many. \
         Nothing goes to standard error, except usage errors, which are plain text and leave standard output empty. All \
         text is ASCII, with other characters written as \\uXXXX. Every key listed for a type is always there; null \
         means unknown or not applicable. start comes first and summary last: without a summary, tka did not finish. \
         Sizes are whole numbers of bytes. Times are RFC 3339.",
    );
    terms(
        roff,
        &[
            (
                "start",
                "schema (now 1), version, command: extract, list or test.",
            ),
            (
                "archive",
                "archive (its number, from 0), path, format (tar, tar.gz, gzip, zip, 7z, rar or null), volumes.",
            ),
            (
                "entry",
                "Listing only: archive, index, path, path_base64 (the raw bytes, if path is not exact), kind, \
                 link_target, size, packed_size, modified, mode, encrypted, method, crc32, unsafe (null, or why \
                 extraction would refuse it).",
            ),
            (
                "result",
                "Extracting and testing: archive, index, path, status (extracted, skipped, renamed or ok), output. \
                 Without -v, only entries that were skipped or renamed.",
            ),
            (
                "error, warning",
                "One for each problem: archive, index, path, kind (a short name such as corrupt or wrong_password), \
                 message, hint.",
            ),
            (
                "done",
                "After the last line about an archive: archive, status (ok, partial, failed or cancelled), destination, \
                 top_level, files, dirs, links, bytes, skipped, renamed, failed, metadata_skipped, verified, \
                 duration_ms.",
            ),
            (
                "summary",
                "status, exit_code, archives, archives_with_problems, files, bytes, duration_ms.",
            ),
        ],
    );
    roff.control("PP", []);
    text(
        roff,
        "Readers must ignore what they do not know: new keys, new types and new values do not change the schema \
         number.",
    );
}

fn powershell(roff: &mut Roff) {
    section(roff, "POWERSHELL");
    text(
        roff,
        "Windows PowerShell 5.1, and PowerShell before 7.4, treat a program's output as text when it is piped or \
         redirected, which damages binary data: do not use -O there. tka cannot detect it.",
    );
    roff.control("PP", []);
    text(
        roff,
        "Windows PowerShell 5.1 pipes text as ASCII, so a password with accents needs --password-file and not \
         --password-stdin.",
    );
    roff.control("PP", []);
    text(
        roff,
        "PowerShell and cmd do not expand wildcards, so on Windows tka expands * and ? in the last part of an archive's \
         name itself. A \\ before a closing quote swallows the quote; leave it off.",
    );
    roff.control("PP", []);
    roff.text([
        roman("For completion, add this to "),
        italic("$PROFILE"),
        roman(":"),
    ]);
    literal(
        roff,
        ["tka completions powershell | Out-String | Invoke-Expression"],
    );
}

/// The whole page.
pub fn page() -> String {
    let page = opening() + &every_option() + &closing();
    // A section starts a paragraph of its own, so one asked for right after its heading is one too many, as
    // `mandoc -Tlint` says. The quoting requests that may stand between the two print nothing.
    let mut heading = false;
    page.split_inclusive('\n')
        .filter(|line| {
            if heading && line.trim_end() == ".PP" {
                return false;
            }
            if !line.starts_with(".ie ") && !line.starts_with(".el ") {
                heading = line.starts_with(".SH ");
            }
            true
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::exit;

    /// The page without the escapes of hyphens, as it reads.
    fn read() -> String {
        page().replace("\\-", "-")
    }

    #[test]
    fn every_option_of_every_command_is_in_the_page_and_described() {
        let page = read();
        let command = args::command();
        for (name, help) in [("x", help::EXTRACT), ("l", help::LIST), ("t", help::TEST)] {
            let listed: Vec<Listed> = groups(help).into_iter().flat_map(|g| g.options).collect();
            for arg in command
                .find_subcommand(name)
                .expect("there")
                .get_arguments()
            {
                let Some(long) = arg.get_long() else { continue };
                assert!(page.contains(&format!("--{long}")), "{name} --{long}");
                if long != "help" {
                    let one = listed.iter().find(|o| o.long == long);
                    assert!(one.is_some_and(|o| !o.description.is_empty()), "{long}");
                }
            }
        }
    }

    #[test]
    fn the_descriptions_are_the_help_texts_ones() {
        let extract = groups(help::EXTRACT);
        let headings: Vec<&str> = extract.iter().map(|g| g.heading.as_str()).collect();
        assert_eq!(
            headings,
            ["Output", "Selection", "Passwords", "Limits", "General"]
        );
        let folder = &extract[0].options[1];
        assert_eq!(folder.long, "folder");
        assert!(folder.description.ends_with("With -o the default is never"));
        assert!(read().contains("Read passwords from stdin, one per line"));
    }

    #[test]
    fn nothing_is_said_twice_and_every_example_says_what_it_does() {
        let page = read();
        assert_eq!(page.matches("asks for one").count(), 0);
        assert_eq!(page.matches("A password is asked for").count(), 1);
        let examples = every_example();
        assert!(examples.iter().all(|(_, said)| !said.is_empty()));
        // None is left over in the list of what the help texts do not say.
        for (unsaid, _) in UNSAID {
            assert!(
                examples.iter().any(|(command, _)| command == unsaid),
                "{unsaid}"
            );
        }
    }

    #[test]
    fn no_paragraph_is_asked_for_right_after_a_heading() {
        let page = read();
        let lines: Vec<&str> = page
            .lines()
            .filter(|l| !l.starts_with(".ie ") && !l.starts_with(".el "))
            .collect();
        assert!(
            lines
                .windows(2)
                .all(|two| !(two[0].starts_with(".SH ") && two[1] == ".PP"))
        );
    }

    #[test]
    fn the_sections_of_the_design_are_there() {
        let page = read();
        for title in [
            "NAME",
            "SYNOPSIS",
            "DESCRIPTION",
            "OUTPUT OPTIONS",
            "LISTING OPTIONS",
            "TESTING OPTIONS",
            "PATTERNS",
            "EXIT STATUS",
            "JSON OUTPUT",
            "POWERSHELL",
            "EXAMPLES",
        ] {
            assert!(
                page.lines().any(|l| l
                    .strip_prefix(".SH ")
                    .is_some_and(|t| t.trim_matches('"') == title)),
                "{title}"
            );
        }
        assert!(page.contains(env!("CARGO_PKG_VERSION")));
        for code in [
            exit::OK,
            exit::ENTRIES_FAILED,
            exit::USAGE,
            exit::UNREADABLE,
            exit::PASSWORD,
            exit::LIMIT,
            exit::INTERRUPTED,
        ] {
            assert!(page.contains(&format!(".TP\n\\fB{code}\\fR\n")), "{code}");
        }
    }
}
