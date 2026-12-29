# CLI design

The command line for tinker-archive. The binary is `tka`. This document is the specification: phases 1 to 4 implement
it, and a phase that finds it wrong says so in its PR. "Must" and plain statements are requirements. "Why" lines are
not.

1. [Principles](#1-principles)
2. [Grammar](#2-grammar)
3. [Choosing archives and entries](#3-choosing-archives-and-entries)
4. [Where output goes](#4-where-output-goes)
5. [Files that already exist](#5-files-that-already-exist)
6. [Passwords](#6-passwords)
7. [What is printed](#7-what-is-printed)
8. [Listing](#8-listing)
9. [Testing](#9-testing)
10. [JSON](#10-json)
11. [Errors and exit codes](#11-errors-and-exit-codes)
12. [Safety](#12-safety)
13. [Formats](#13-formats)
14. [Help, completions and man page](#14-help-completions-and-man-page)
15. [Phases](#15-phases)
16. [What the engine must provide](#16-what-the-engine-must-provide)
17. [Acceptance tests](#17-acceptance-tests)
18. [Rejected](#18-rejected)
19. [Sources](#19-sources)

## 1. Principles

- The shortest command does the right thing: `tka photos.zip` extracts it, tidily, into the current folder.
- Nothing is overwritten unless the user said so, in the command or at a prompt.
- The same command gives the same result on every platform, on a terminal or in a script. A terminal only adds
  questions, progress and colour.
- Speed includes the front end: no config file, no update check, no line per file unless asked.
- Every error says what happened, to which file, and what to do next.

A first look:

```console
$ tka photos.zip
Extracted photos.zip to photos/ (1,204 files, 356.2 MB, 1.8 s)

$ tka project-1.0.tar.gz
Extracted project-1.0.tar.gz to project-1.0/ (212 files, 8.1 MB, 0.1 s)

$ tka app.log.gz
Extracted app.log.gz to app.log (1 file, 48.2 MB, 0.2 s)
```

Examples use `$` for any shell. They use double quotes because those work in bash, zsh, PowerShell and cmd alike, while
cmd passes single quotes through as part of the text.

## 2. Grammar

```
tka [OPTIONS] ARCHIVE...            extract (the same as `tka x`)
tka x|extract [OPTIONS] ARCHIVE...
tka l|list    [OPTIONS] ARCHIVE...
tka t|test    [OPTIONS] ARCHIVE...
tka completions SHELL
tka help [COMMAND]
tka -h|--help, tka -V|--version
```

**The name stays `tka`.** It is short, and no crates.io crate or Homebrew formula uses it (checked 2026-12-29).

**The command, if any, is the first argument.** If the first argument is not a command word, `-h`, `--help`, `-V` or
`--version`, `x` is inserted before it. So `tka -o out a.zip` works, and a file named `l` is reached with `tka ./l`.
Command words are lower case. After the command, options and archives may come in any order. `--` ends the options.

**No arguments:** print the top-level help to stderr, exit 2.

**Letters follow 7z and unrar** (`x`, `l`, `t`). In tar, `t` means list. The clash is handled with a hint, not by
accepting both, because `t` must mean one thing.

### Options

A repeated option that takes one value is a usage error, except `-i` and `-e`, which may be repeated.

| Option | x | l | t | Meaning | Default |
|---|---|---|---|---|---|
| `-o`, `--output DIR` | x | | | Extract into DIR, created if missing. `-C` and `-d` are accepted as aliases | current folder |
| `--folder WHEN` | x | | | `auto`, `always`, `never`: make a folder named after the archive | `auto`; `never` with `-o` or stdin |
| `--strip-components N` | x | | | Drop N leading folders from each path | 0 |
| `-i`, `--include PATTERN` | x | x | x | Only entries that match | all |
| `-e`, `--exclude PATTERN` | x | x | x | Leave out entries that match. Wins over `-i` | none |
| `--ignore-case` | x | x | x | Match patterns without regard to case | off |
| `--overwrite MODE` | x | | | `ask`, `fail`, `skip`, `replace`, `rename` | `ask` if interactive, else `fail` |
| `-y`, `--yes` | x | | | The same as `--overwrite replace` | |
| `-O`, `--stdout` | x | | | Write file contents to stdout, not to disk | off |
| `-1`, `--names` | | x | | One path per line and nothing else | off |
| `--password-file FILE` | x | x | x | Read passwords from FILE, one per line | |
| `--password-stdin` | x | x | x | Read passwords from stdin, one per line | |
| `--max-size SIZE` | x | x | x | Stop an archive after this much output | `none` |
| `--max-ratio N` | x | x | x | Stop an archive that expands more than N times | `1000` |
| `--max-entries N` | x | x | x | Stop an archive with more entries than this | `5000000` |
| `--max-memory SIZE` | x | x | x | Memory budget for decoding | a quarter of RAM, 512 MB to 4 GB |
| `--threads N` | x | | x | Worker threads, 1 or more | one per core |
| `--json` | x | x | x | Machine output, see [JSON](#10-json) | off |
| `-v`, `--verbose` | x | x | x | x and t: a line per entry. l: more columns | off |
| `-q`, `--quiet` | x | | x | Only warnings and errors | off |
| `--no-input` | x | x | x | Never ask anything | off |
| `--color WHEN` | x | x | x | `auto`, `always`, `never` | `auto` |
| `-h`, `--help` | x | x | x | Help for this command | |

The `--max-*` options also take `none`, except `--max-memory`. SIZE is a number, optionally with a fraction and a unit:
`B`, `K`/`KB`, `M`/`MB`, `G`/`GB`, `T`/`TB` are powers of 1000; `KiB`, `MiB`, `GiB`, `TiB` are powers of 1024. Case does
not matter.

Usage errors (exit 2, nothing done), besides unknown options and bad values:

- `-y` with `--overwrite`; `-q` with `-v`; `-1` with `-v` or `--json`; `--password-file` with `--password-stdin`.
- `-O` with any of `-o`, `--folder`, `--strip-components`, `--overwrite`, `-y`, `--json`, `-v`.
- `--overwrite ask` when not interactive, or with `--json` or `--no-input`.
- `-` (stdin) together with another archive, with `--password-stdin`, or when stdin is a terminal.
- `--password-stdin` when stdin is a terminal.
- `-` (stdin) with `--folder auto` or `--folder always`, because there is no name for the folder:
  `hint: choose the folder with -o DIR`.

**Interactive** means stdin and stderr are both terminals, and neither `--json` nor `--no-input` was given. Only then
does tka ask questions. If the terminal cannot be opened for a password, as in some Git Bash windows, treat the run as
not interactive. `--no-input` exists because AI agents and some job runners give a program a terminal but nobody to
answer.

### Help for old habits

These are hints on an error. tka never runs the corrected command itself.

| Typed | Result |
|---|---|
| `tka xf a.tgz`, `tka -xvf a.tgz -C out` | exit 2, `hint: no letters needed: tka x a.tgz -C out` |
| `tka tf a.tgz` | exit 2, `hint: to list an archive: tka l a.tgz` |
| `tka a.zip docs/readme.md` | exit 3, `hint: to extract only that entry: tka x a.zip -i "docs/readme.md"` |
| `tka a.rar out/` | exit 3, `hint: to choose the output folder: tka x a.rar -o out/` |
| `tka e a.7z`, `tka p a.7z` | exit 3, hint names `tka x`, or `tka x -O` for `p` |
| `tka c a.zip dir`, `tka a a.zip dir` | exit 3, `hint: tka only extracts. Use another tool to create archives` |
| `tka --json l a.zip` | exit 3, `hint: the command goes first: tka l --json a.zip` |

The tar-style check runs before parsing: the first argument has two or more characters after an optional `-`, uses only
the letters `x t c v z j J f p k O`, includes `x`, `t` or `c`, and is not the name of an existing file. The others are
chosen when an archive argument does not exist. The `out/` hint applies if the argument ends in a separator or is an
existing folder.

Habits that just work: `tka x a.zip -oout -y` (7z), `tka a.zip -d out` (unzip), `tka x a.tgz -C out` (tar).

## 3. Choosing archives and entries

### Several archives

`tka *.zip` extracts each one, in the order given. Every positional argument is an archive. Archives run one at a time,
each using all threads. A failed archive does not stop the next.

All archive arguments are looked up before any work starts. If one does not exist, tka reports every missing one, does
nothing and exits 3.

*Why:* unzip and 7z read later arguments as entry names, so an unquoted `unzip *.zip` goes wrong in bash. Checking first
also means `tka a.zip readme.md` does not extract everything when the user meant one file.

### Wildcards in archive arguments

Unix shells expand wildcards. PowerShell and cmd on Windows pass `*.zip` through unchanged, so on Windows tka expands
`*` and `?` itself, in the last path component only, case-insensitively, sorted by name, files only. `[` is an ordinary
character. A Windows file name cannot contain `*` or `?`, so there is no ambiguity. On other systems tka never expands
an archive argument. No match is an error: `error: *.zip: no files match`, kind `not_found`, exit 3.

### Selecting entries

`-i` and `-e` take one PATTERN each and may be repeated. An entry is selected if it matches any `-i` (or there is none)
and no `-e`. Patterns match the entry's path in the archive, before `--strip-components`, with `/` separators and no
leading `./`.

| Pattern | Matches |
|---|---|
| `*` | any characters except `/` |
| `**` | any characters including `/` |
| `?` | one character except `/` |
| `[abc]`, `[a-z]`, `[!a]` | one character in, or not in, the set |
| no `/` in the pattern | the last component, at any depth: `*.txt` matches `a.txt` and `docs/a.txt` |
| a `/` in the pattern | the whole path from the top: `docs/*.txt` |
| a leading `/` | anchors a single name to the top: `/README.md` |
| a pattern that matches a folder | everything inside it too: `docs` |

- `**/` also matches nothing, so `src/**/*.rs` matches `src/main.rs`. A trailing `/` is ignored.
- A pattern equal to an entry's path, character for character, always matches it. A path copied from `tka l` therefore
  works even if it contains `[`.
- There is no escape character. `[*]` matches a star, `[[]` a bracket. An unclosed `[` is an ordinary character.
- On Windows `\` in a pattern means `/`, so `docs\a.txt` works. Elsewhere it is an ordinary character.
- Matching is case-sensitive on every platform unless `--ignore-case` is given.
- An `-i` pattern that matches nothing in any of the archives is an error (exit 1). Entries matched by other patterns
  are still extracted. An `-e` pattern that matches nothing is fine.

```console
$ tka x site.zip -i "docs/**/*.md" -e "drafts"
Extracted site.zip to docs/ (14 files, 96.0 KB, 0.0 s)

$ tka x site.zip -i "readme.md"
error: no entry matches readme.md
  hint: README.md does. Matching is case-sensitive; add --ignore-case, or run: tka l site.zip
```

The hint names a match that differs only by case, if there is one. If the pattern starts and ends with `'`, the hint is
`use double quotes in cmd`. In bash and zsh an unquoted pattern may be expanded by the shell first, so the help shows it
quoted.

*Why options, not positional arguments:* a list of archives and a list of entries cannot both be positional without
guessing.
*Why `-e` and not `-x`:* `tka -xf a.tgz` would then parse as "exclude f".

### stdin and stdout

`tka -` or `tka x -` reads the archive from stdin. It works for tar, tar.gz and gzip. ZIP, 7z and RAR need to seek and
give an error, even if stdin is redirected from a file, so the behaviour does not depend on how it was called. A command
with no archive is a usage error; if stdin is not a terminal, with `hint: to read the archive from stdin: tka -`.

`-O` writes the contents of the selected files to stdout, one after another in archive order, with nothing in between.
Links and folders are ignored. If nothing is selected, that is a `no_match` error. All messages go to stderr and there
is no result line. The bytes are not filtered, even on a terminal, the same as `cat`.

```console
$ curl -sL https://example.com/project-1.0.tar.gz | tka - -o src --strip-components 1
Extracted stdin to src/ (212 files, 8.1 MB, 0.9 s)

$ tka x backup.tar.gz -O -i "etc/hosts" | grep build
10.0.0.7 build
```

Windows PowerShell 5.1 and PowerShell before 7.4 convert a program's output to text when it is piped or redirected,
which damages binary data. The man page says so. tka cannot detect it.

If stdout is closed early (`| head`), tka stops writing to it and says nothing. With `-O`, `l` and `t`, it stops and
exits 0. When extracting to disk it finishes the job, and the exit code describes the extraction.

## 4. Where output goes

The base is `-o DIR`, or the current folder. It is never the archive's own folder.

**`--folder auto`** (the default without `-o`): look at the top-level names of what would be written.

- One name: extract it straight into the base. `project-1.0/` appears as `project-1.0/`, not `project-1.0/project-1.0/`.
- More than one: create a folder named after the archive in the base, and extract into that.

- **`--folder never`** (the default with `-o`, and the only choice for stdin): extract straight into the base.
- **`--folder always`**: always use the folder named after the archive.

| Command | Result for an archive with several top-level items |
|---|---|
| `tka photos.zip` | `./photos/...` |
| `tka photos.zip -o .` | `./...`, the classic "extract here" |
| `tka photos.zip -o D:\pics` | `D:\pics\...` |
| `tka a.zip b.zip -o out` | both merged in `out/`; a clash follows the overwrite policy |
| `tka a.zip b.zip -o out --folder always` | `out/a/...`, `out/b/...` |

*Why `-o` turns the folder off:* the user has named the folder. unzip `-d`, 7z `-o`, tar `-C` and Expand-Archive all
extract directly into it, and a script must not get a different layout because an archive gained a second top-level
file.

Rules for `auto`:

- Count names after selection and stripping, ignoring entries that are refused as unsafe. Entries skipped because they
  exist still count. Names that are the same path on this file system count once.
- An existing folder is reused and merged into, following the overwrite policy per file. tka does not invent
  `photos (2)`.
- An archive with no entries creates nothing: `Extracted empty.zip (it is empty)`, exit 0.

**The folder's name** is the archive's file name without its archive suffix, compared without case: `.tar.gz`, `.tgz`,
`.tar`, `.gz`, `.zip`, `.7z`, `.rar`, `.zip.001`, `.7z.001`, `.part1.rar` (any digits), `.r00`, `.z01`; otherwise the
last extension, if any. Then trailing dots and spaces are removed. If the result is empty, use `archive`. If it is a
reserved Windows name, or a file already has that name (such as the archive itself when it has no extension), append
`-extracted`.

**`--strip-components N`** applies after selection. An entry with N components or fewer is left out, as in tar. If that
leaves nothing, it is a `no_match` error. A name is checked for safety before and after stripping, so stripping cannot
make an unsafe name acceptable.

### Archives that can only be read forwards

For tar, tar.gz and gzip the top-level names are not known until the end. The final layout must still be exactly what
the rule says. Decoding the archive twice every time is not acceptable. The intended method, for the engine to refine, is below.

This applies to `--folder auto` only; otherwise the place is known from the start. `NAME` is the archive-named folder,
chosen by the rules above before anything is written. `T` is the first top-level name. Names are compared the way the
base's file system compares them, so on Windows and macOS `Photos` and `photos` are equal.

1. **Neither `base/T` nor `base/NAME` exists:** write to `base/T` directly. Everything in it is then ours. If no second
   top-level name appears, that is the result.
2. **Either of them exists:** read the archive once without writing to learn the layout, then extract to the final
   place. The overwrite policy then applies to the real paths, and nothing is moved. Plain gzip has one item, so it
   never needs this extra read.
3. **A second top-level name appears after step 1:** finish the writes in flight and close the files, then:
   - if `T` and `NAME` differ, create `NAME` and move `T` into it;
   - if they are equal, move `base/T` to an unused temporary name in the base, create `NAME`, and move the temporary
     item to `NAME/T`. So `photos.tar` with `photos/` and `LICENSE` ends as `photos/photos/` and `photos/LICENSE`.

   Then carry on in `NAME`. Creating `NAME` must fail if it has appeared in the meantime; treat that as a failed move.
   The second name usually comes early, because a `LICENSE` next to a `README.md` shows up in the first few entries. The
   engine may also look ahead within its buffer budget to avoid the move.
4. **A move fails,** as it can on Windows while a virus scanner has a file open: retry for up to 2 seconds, with short
   pauses. If it still fails, delete what was written for this archive and start it again, now extracting straight into
   `NAME`. The layout is still right and only time is lost. Counts, limits and progress start again too, and a password
   that worked is not asked for again. If something cannot be deleted either, stop this archive with an `io` error that
   names what is left behind, `{path}: cannot remove ({system message})`, exit 3. Later archives still run.

Ctrl+C ends the retries at once. An item that has its temporary name is first moved back if possible. Never move or
delete anything that tka did not create for this archive.

## 5. Files that already exist

| Mode | An existing file | Exit code |
|---|---|---|
| `ask` | asks | 0 |
| `fail` | is left alone and reported; the other entries are still extracted | 1 |
| `skip` | is left alone and counted | 0 |
| `replace` | is replaced once the new file is complete | 0 |
| `rename` | is left alone; the new file becomes `name (1).ext` | 0 |

The default is `ask` when interactive and `fail` otherwise. Existing folders are not a conflict.

*Why `fail` carries on:* extraction is parallel, so stopping at the first clash would leave a different set of files
each time. This way the result is always the same. GNU tar's `--keep-old-files` does this too. *Why not overwrite in
scripts:* losing a file cannot be undone, and `-y` is two characters.

- `rename` puts ` (N)` before the last extension, using the lowest free N from 1: `a.txt` to `a (1).txt`, `.env` to
  `.env (1)`. A name so long that ` (1)` does not fit is reported as an error for that entry: a known limit.
- An existing link is itself the conflict. `replace` replaces the link and never writes to its target.
- tka never replaces a folder with a file, or a file with a folder. With `rename` the new file is renamed. A folder that
  meets a file fails in every mode but `skip`. `ask` does not ask about these; it treats them as `fail`.
- Two entries with the same path in one archive are a conflict like any other. So are two whose names the disk takes
  for one, as `Name.txt` and `name.txt` on Windows or macOS.
- What an entry replaces of the same archive's is not counted: the result line and `--json` count what is on disk. When
  the two names were spelled differently, tka warns, naming both (`merged_names`), since two files of the archive have
  become one. An exact repeat of a path, which is how a tar is updated, is not remarked on.
- An archive named in the command, or one of its volumes, is never replaced, not even with `-y`. It is an `exists`
  error.

The question goes to stderr. Workers may continue with other entries while it waits, but only one question is shown at a
time.

```console
$ tka photos.zip
photos/img_001.jpg already exists.
  on disk:     4.1 MB  2026-02-11 09:30
  in archive:  4.2 MB  2026-03-02 17:05
Replace it? [y]es, [n]o, [a]ll, [s]kip all, [r]ename all, [q]uit: s
Extracted photos.zip to photos/ (1,180 files, 349.0 MB, 2.0 s; 24 skipped)
```

`y` and `n` decide this file. `a`, `s` and `r` decide this file and every later one in the run, including later
archives. `q` stops as Ctrl+C does. Case does not matter. Anything else, including an empty line, asks again. End of
input counts as `q`.

In a script:

```console
$ tka photos.zip --no-input
error: photos.zip: photos/img_001.jpg: already exists
error: photos.zip: photos/img_002.jpg: already exists
  hint: choose with --overwrite replace, skip or rename
Extracted photos.zip to photos/ with 2 problems (1,202 files, 348.0 MB, 1.8 s)
$ echo $?
1
```

## 6. Passwords

There are three ways to give one: the prompt, `--password-file FILE` and `--password-stdin`. There is no
`--password VALUE` and no environment variable. `tka x a.7z -p...` and `--password=...` are usage errors with
`hint: passwords are not accepted on the command line. Use --password-file or --password-stdin`. The error must not
repeat the value.

*Why no environment variable:* it leaks into child processes and diagnostics, and a file or a pipe covers the same uses.

**File and stdin format:** read to the end before doing any work. UTF-8, one password per line, at most 64 KB. A byte
order mark is removed, and a file that starts with a UTF-16 mark is read as UTF-16, because `>` in Windows PowerShell
writes that. Line endings (LF or CRLF) are not part of the password; spaces are. Empty lines are ignored. No passwords
at all is a usage error. Passwords are tried in order for each archive, so one file can serve several archives. Windows
PowerShell 5.1 pipes text as ASCII, so a password with accents needs a file there; the man page says so.

**Prompt:** only if interactive, only when an encrypted item is reached, on the terminal, without echo.

```console
$ tka secret.7z
Password for secret.7z:
Wrong password. Try again (2 of 3):
Extracted secret.7z to secret/ (12 files, 3.4 MB, 0.6 s)
```

- Three attempts per archive. An empty answer gives up on this archive (`password_required` without a hint, exit 4) and
  moves to the next.
- A password that worked is remembered for the rest of the run and tried first, silently, on later archives. Then come
  the passwords from the file or stdin, then the prompt.
- In a ZIP where entries have different passwords, tka asks again for the first entry that none of the known ones open:
  `Password for docs/a.txt in mixed.zip:`.
- Entries that are not encrypted are extracted even if no password is found.
- Some formats cannot tell a wrong password from damage. Then the message is
  `wrong password, or the archive is damaged`, still with kind `wrong_password`. Ask again only if nothing from the
  archive has been written yet.
- Listing asks only if the names themselves are encrypted.
- Passwords are kept in memory that is cleared on drop, and never appear in output, JSON, errors or panics.

```console
$ tka secret.7z --no-input
error: secret.7z: a password is needed
  hint: run tka in a terminal to be asked, or use --password-file or --password-stdin
Nothing was extracted from secret.7z
$ echo $?
4
```

## 7. What is printed

| Stream | Content |
|---|---|
| stdout | the result line, listings, `-v` lines, JSON, `-O` contents, `--help`, `--version`, completions |
| stderr | progress, questions, warnings, errors, hints |

*Why the result line is on stdout:* it is the command's output, and some job runners treat anything on stderr as
failure. A successful run without a terminal writes nothing to stderr.

### Result line

One line for each archive:

```
Extracted ARCHIVE to PLACE (FILES, SIZE, TIME)
Extracted ARCHIVE to PLACE with N problems (FILES, SIZE, TIME)
Nothing was extracted from ARCHIVE
```

- PLACE is what the user would open next: the single top-level item, or the folder. Folders end in a separator. It is
  relative if inside the current folder, otherwise as in `-o`. It uses the platform's separator. The current folder
  itself is `./` or `.\`.
- FILES counts regular files and links. Extra counts follow a semicolon: `; 24 skipped, 3 renamed`. Entries left out
  because of `-i` and `-e` are not mentioned.
- "Nothing was extracted" is used when no file or link was kept and at least one entry or the archive failed. It
  describes what is on disk, not what was started.
- If `-i` and `-e` select nothing in an archive, it has no result line.
- With two or more archives a last line follows: `3 archives, 1 with problems (4,310 files, 1.2 GB, 3.1 s)`, or without
  the middle part.

Numbers use `,` for thousands and `.` for decimals in every locale. Sizes: under 1000 as `512 B`, otherwise one decimal
and `KB`, `MB`, `GB` or `TB`, powers of 1000. Times: `1.8 s` under a minute, then `2:05`, then `1:02:05`. Singular for
one: `1 file`.

### Verbose and quiet

`-v` for `x` prints a line for each entry when it is finished, in no particular order:

```console
$ tka x site.zip -v --overwrite rename
docs/
docs/a.md
docs/b.md -> docs/b (1).md
Extracted site.zip to docs/ (2 files, 12.4 KB, 0.0 s; 1 renamed)
```

Skipped entries read `docs/b.md (skipped, already exists)`. For `t` the lines read `docs/a.md: OK`. `-v` also adds
notes, such as `note: report.zip is a RAR archive`, on stderr. `-q` removes the result line and progress. It does not
remove warnings, errors or questions.

### Progress

Shown only if stderr is a terminal, `TERM` is not `dumb`, and none of `-q`, `--json` or `-v` is given. It first appears
after 250 ms, so short jobs stay clean, and is redrawn at most 10 times a second from the engine's counters. One line,
erased before anything else is printed:

```
photos.zip  [#########-----------]  45%  160.1 MB of 356.2 MB  412.0 MB/s  0:01 left
[2/5] logs.tar.gz  160.1 MB  412.0 MB/s  0:03
```

- With a known output total, the percentage is output bytes. Otherwise it is compressed bytes read of the file's size,
  and `of ...` is left out. From stdin there is no percentage or bar, and elapsed time replaces time left (second line
  above).
- It never exceeds the width less one column. Drop parts in this order until it fits: time, `of ...`, speed, bar. Then
  shorten the name in the middle with `...`. Under 20 columns show only the percentage or size. If the width is unknown,
  use 80.
- It uses `\r` and spaces, no escape sequences, so it works on an old Windows console.

### Colour

`error:` red, `warning:` yellow, `hint:` cyan, folder names in listings blue. Nothing depends on colour alone. In
`auto`, each stream has colour if it is a terminal, `TERM` is not `dumb`, and `NO_COLOR` is unset or empty. `--color`
overrides `NO_COLOR`, as no-color.org asks. On Windows turn on virtual terminal processing; if that fails, no colour.

### Character sets

Everything tka writes itself is ASCII: bars, dots, quotes. Only file names go beyond that. On a Windows console they are
written as Unicode, which Rust's standard library does; a font without the glyph shows a box. Into a pipe or file, text
is UTF-8 on every platform. tka never changes the console's code page, because the change would outlive it.

### Printing names safely

An archive controls its names, and a name can contain terminal escape sequences. Every name, link target, path and
message taken from an archive or the command line goes through one function before printing, on a terminal or not:

| Character | Printed as |
|---|---|
| U+0000 to U+001F and U+007F | `\n`, `\r`, `\t`, otherwise `\x1b` style |
| U+0080 to U+009F | `\u{9b}` style |
| U+061C, U+200E, U+200F, U+2028 to U+202E, U+2066 to U+2069, U+FEFF | `\u{202e}` style |
| bytes that could not be decoded | `\xff` style, one per byte |

A real backslash is printed as it is, so the printed form can be ambiguous. JSON is exact. The only unfiltered output is
`-O`.

## 8. Listing

```console
$ tka l project-1.0.tar.gz
      Size  Modified          Name
         -  2026-03-01 10:12  project-1.0/
    1.2 KB  2026-03-01 10:12  project-1.0/README.md
   48.3 KB  2026-03-01 10:11  project-1.0/src/main.rs
         -  2026-03-01 10:12  project-1.0/latest -> src/main.rs

3 files, 1 folder, 49.5 KB (tar.gz, 12.3 KB on disk)
```

- Rows are in archive order and printed as they are read, so column widths are fixed: size right-aligned in 10, two
  spaces, date in 16, two spaces, name. The name is last and never shortened, so a narrow terminal just wraps it.
- `-` means "does not apply", `?` means "not known". Folders end in `/`. Links show ` -> target`; hard links
  ` => target`.
- Dates are local time. A ZIP date without a zone is shown as stored.
- With several archives, each table starts with `photos.zip:` and an empty line separates them. The footer is part of
  each table.
- The footer adds `, encrypted` inside the brackets if any entry is.
- Entries that would be refused are marked by a warning after the footer:
  `warning: 2 entries have unsafe names or links and would not be extracted. Run with -v to see which`.

`-v` shows exact bytes, seconds, and more columns. `Flags` has `e` for encrypted and `!` for unsafe:

```console
$ tka l -v site.zip
           Size           Packed  Modified             Mode        Method        CRC-32    Flags  Name
              -                -  2026-03-01 10:12:00  drwxr-xr-x  -             -                docs/
         12,410            4,102  2026-03-01 10:12:08  -rw-r--r--  deflate       9a3e11c0  e      docs/a.md

1 file, 1 folder, 12.4 KB (zip, 4.4 KB on disk, encrypted)
```

Widths: 15, 15, 19, 10, 12, 8, 5, name. Methods are lower case: `store`, `deflate`, `lzma2`, `aes256+lzma2`.

`-1` prints one path per line, folders ending in `/`, no header or footer, names made safe as above. It is for `grep`
and `fzf`. Programs should use `--json`.

*Why sizes are rounded by default:* people compare sizes, they do not add them up. Exact values are in `-v` and JSON.

## 9. Testing

`tka t` decodes everything selected, checks what the format allows, and writes nothing.

```console
$ tka t photos.zip old.zip
photos.zip: OK (1,204 files, 356.2 MB, 0.9 s)
error: old.zip: img/007.jpg: the data is damaged (checksum does not match)
  hint: download or copy the archive again
old.zip: FAILED, 1 problem (311 files, 88.0 MB, 0.3 s)
2 archives, 1 with problems (1,515 files, 444.2 MB, 1.2 s)
$ echo $?
1
```

FILES counts the files that passed. A plain tar has no checksums for contents, so its line is
`a.tar: readable, but tar has no checksums to verify (212 files, 8.1 MB, 0.0 s)`, exit 0. Unsafe names are not a test
failure. They give the same warning as in a listing. Limits apply, so testing an archive bomb stops.

## 10. JSON

`--json` works with `x`, `l` and `t`. It writes one JSON object per line (NDJSON) to stdout, for one archive or many.
Nothing goes to stderr, except usage errors (exit 2), which are plain text and leave stdout empty.

*Why lines, not one document:* listing a large archive streams, several archives need no special case, and an
interrupted run is still readable up to the point it stopped. `jq` and PowerShell's `ConvertFrom-Json` both read it
directly (tested in 5.1 and 7.6).

Rules:

- All text is ASCII. Other characters are written as `\uXXXX`, so no console or pipe encoding can damage them.
- Every key listed for a type is always present. `null` means unknown or not applicable.
- `start` is first and `summary` is last. If there is no `summary`, the program did not finish.
- Paths of entries use `/` and have no trailing `/`. Paths on disk are absolute and use the platform's separator.
- Sizes are integers of bytes. They can be above 2^53.
- `modified` is RFC 3339 in UTC (`2026-03-01T10:12:00Z`), with a fraction if there is one. A ZIP date without a zone has
  no `Z`.

**Versioning.** `start.schema` is 1. These do not change it, so readers must ignore what they do not know: new keys, new
types, and new values of `format`, `method`, `kind` and `unsafe`. Removing or renaming a key, or changing a meaning,
raises it.

### Types

`start`

| Key | Value |
|---|---|
| `type`, `schema` | `"start"`, `1` |
| `version` | tka's version |
| `command` | `extract`, `list` or `test` |

`archive`: before anything else about that archive, also if it could not be opened

| Key | Value |
|---|---|
| `archive` | number, from 0, in the order processed; other types use it to refer here |
| `path` | absolute path, or `"-"` |
| `format` | `tar`, `tar.gz`, `gzip`, `zip`, `7z`, `rar`, or `null` if not recognised |
| `volumes` | absolute paths of all parts, in order; one item for an ordinary archive; empty for stdin |

`entry`: `list` only

| Key | Value |
|---|---|
| `archive`, `index` | archive number; position in the archive, from 0, counting entries that were not selected |
| `path` | decoded path; bytes that could not be decoded become U+FFFD |
| `path_base64` | the raw bytes, only if `path` is not exact, else `null` |
| `kind` | `file`, `dir`, `symlink`, `hardlink`, `other` |
| `link_target` | text, for links |
| `size`, `packed_size` | bytes |
| `modified`, `mode` | time; octal text such as `"0644"` |
| `encrypted` | boolean |
| `method`, `crc32` | as in `l -v`; eight hex digits |
| `unsafe` | `null`, or why extraction on this platform would refuse it: `absolute_path`, `parent_path`, `device_or_drive`, `stream`, `reserved_name`, `trailing_dot_or_space`, `invalid_character`, `link_outside` |

`result`: `extract` and `test`. Without `-v`, only entries that were `skipped` or `renamed`. With `-v`, every entry that
did not fail

| Key | Value |
|---|---|
| `archive`, `index`, `path` | as in `entry` |
| `status` | `extracted`, `skipped`, `renamed`; for `test`, `ok` |
| `output` | path written, or `null` |

`error` and `warning`: one per problem, never shortened

| Key | Value |
|---|---|
| `archive` | number, or `null` if it is about the whole run |
| `index`, `path` | the entry, or `null` if it is about the archive. For `no_match`, `path` is the pattern |
| `kind` | from the tables in [section 11](#11-errors-and-exit-codes) |
| `message`, `hint` | text for people, may change at any time; `hint` can be `null` |

`done`: after the last line about an archive

| Key | Value |
|---|---|
| `archive` | number |
| `status` | `ok`; `partial`: finished, but entries failed; `failed`: stopped early; `cancelled` |
| `destination` | folder that entry paths are relative to, for `extract`, else `null` |
| `top_level` | the single item created in `destination`, or `null` if there are several or none |
| `files`, `dirs`, `links`, `bytes` | extracted, listed or passed the test; `bytes` is `null` if a listed size is unknown |
| `skipped`, `renamed`, `failed` | entries |
| `metadata_skipped` | macOS metadata entries left out, see [Formats](#13-formats) |
| `verified` | for `test`: `true`, or `false` if the format has no checksums; else `null` |
| `duration_ms` | integer |

`summary`

| Key | Value |
|---|---|
| `status` | the worst of the archives: `cancelled`, `failed`, `partial`, `ok`. An error about the whole run counts as `partial` |
| `exit_code` | the process exit code |
| `archives`, `archives_with_problems` | counts |
| `files`, `bytes`, `duration_ms` | totals |

### Examples

`tka l site.zip --json`

```json
{"type":"start","schema":1,"version":"0.2.0","command":"list"}
{"type":"archive","archive":0,"path":"C:\\work\\site.zip","format":"zip","volumes":["C:\\work\\site.zip"]}
{"type":"entry","archive":0,"index":0,"path":"docs","path_base64":null,"kind":"dir","link_target":null,"size":null,"packed_size":null,"modified":"2026-03-01T10:12:00","mode":"0755","encrypted":false,"method":null,"crc32":null,"unsafe":null}
{"type":"entry","archive":0,"index":1,"path":"docs/caf\u00e9.md","path_base64":null,"kind":"file","link_target":null,"size":12410,"packed_size":4102,"modified":"2026-03-01T10:12:08","mode":"0644","encrypted":false,"method":"deflate","crc32":"9a3e11c0","unsafe":null}
{"type":"entry","archive":0,"index":2,"path":"../evil.sh","path_base64":null,"kind":"file","link_target":null,"size":20,"packed_size":20,"modified":"2026-03-01T10:12:08Z","mode":null,"encrypted":false,"method":"store","crc32":"0badf00d","unsafe":"parent_path"}
{"type":"warning","archive":0,"index":null,"path":null,"kind":"unsafe_entries","message":"1 entry has an unsafe name or link and would not be extracted","hint":null}
{"type":"done","archive":0,"status":"ok","destination":null,"top_level":null,"files":2,"dirs":1,"links":0,"bytes":12430,"skipped":0,"renamed":0,"failed":0,"metadata_skipped":0,"verified":null,"duration_ms":2}
{"type":"summary","status":"ok","exit_code":0,"archives":1,"archives_with_problems":0,"files":2,"bytes":12430,"duration_ms":3}
```

`tka x site.zip --json --overwrite rename`

```json
{"type":"start","schema":1,"version":"0.2.0","command":"extract"}
{"type":"archive","archive":0,"path":"C:\\work\\site.zip","format":"zip","volumes":["C:\\work\\site.zip"]}
{"type":"result","archive":0,"index":1,"path":"docs/caf\u00e9.md","status":"renamed","output":"C:\\work\\docs\\caf\u00e9 (1).md"}
{"type":"error","archive":0,"index":2,"path":"../evil.sh","kind":"unsafe_name","message":"unsafe name, not extracted (it points outside the folder)","hint":"tka never extracts these. If you trust the archive, use another tool"}
{"type":"done","archive":0,"status":"partial","destination":"C:\\work","top_level":"docs","files":1,"dirs":1,"links":0,"bytes":12410,"skipped":0,"renamed":1,"failed":1,"metadata_skipped":0,"verified":null,"duration_ms":4}
{"type":"summary","status":"partial","exit_code":1,"archives":1,"archives_with_problems":1,"files":1,"bytes":12410,"duration_ms":5}
```

`tka t secret.7z --json`

```json
{"type":"start","schema":1,"version":"0.3.0","command":"test"}
{"type":"archive","archive":0,"path":"/home/sam/secret.7z","format":"7z","volumes":["/home/sam/secret.7z"]}
{"type":"error","archive":0,"index":null,"path":null,"kind":"password_required","message":"a password is needed","hint":"run tka in a terminal to be asked, or use --password-file or --password-stdin"}
{"type":"done","archive":0,"status":"failed","destination":null,"top_level":null,"files":0,"dirs":0,"links":0,"bytes":0,"skipped":0,"renamed":0,"failed":0,"metadata_skipped":0,"verified":false,"duration_ms":1}
{"type":"summary","status":"failed","exit_code":4,"archives":1,"archives_with_problems":1,"files":0,"bytes":0,"duration_ms":2}
```

If archive arguments do not exist, the output is `start`, then `archive` (`format` null), `error` and `done` for each
missing one, then `summary`.

An interrupted run still ends with `done` and `summary`, with status `cancelled` and exit code 130. There is no `error`
for it.

There are no progress events. No known reader needs them: the desktop app uses the engine directly. They can be added
later as a new type without a new schema number.

## 11. Errors and exit codes

| Code | Meaning |
|---|---|
| 0 | Everything asked for was done. Skipping on request counts as done |
| 1 | Finished, but some entries failed or were refused |
| 2 | The command line is wrong. Nothing was done |
| 3 | An archive could not be read to its end, or the output folder could not be used |
| 4 | A password is missing or wrong |
| 5 | A safety limit stopped an archive |
| 130 | Interrupted by Ctrl+C, or `q` at a question |

If several apply, the highest wins. That one rule covers several archives and mixed failures. JSON gives the detail. A
crash exits 101, Rust's default, and is always a bug.

*Why not 7z's or unzip's numbers:* they disagree with each other, and Rust's `clap` already uses 2 for usage errors.

### Format

```
error: ARCHIVE: ENTRY: what happened
  hint: what to do next
```

ARCHIVE is the path as typed. ENTRY is there only if it is about one entry. No full stop at the end. Text from the
operating system is added in brackets. Errors appear when they happen. Consecutive errors of one kind in one archive
share one hint, after the last. At most 20 entry errors are printed for each archive, then
`and 312 more. Use -v or --json to see them all`. Warnings use `warning:` in the same form, and those about entries are
held to 20 in the same way: `and 312 more warnings. Use -v or --json to see them all`.

### Kinds and wording

Messages are shown without the `ARCHIVE: ENTRY:` prefix, which is how JSON has them. `{}` is filled in. "Scope" says if
it ends the archive or only the entry. If both, the exit code is given for each.

| Kind | Scope | Exit | Message | Hint |
|---|---|---|---|---|
| `not_found` | archive | 3 | `no such file` | see [old habits](#help-for-old-habits), else `check the name and folder` |
| `is_directory` | archive | 3 | `this is a folder, not an archive` | `name the archive file inside it` |
| `not_an_archive` | archive | 3 | `not an archive` | `it looks like {guess}`, see [Formats](#13-formats), else `it may be damaged or only partly downloaded` |
| `unsupported_format` | archive | 3 | `{format} archives are not supported` | `use another tool for this one` |
| `needs_seek` | archive | 3 | `{format} archives cannot be read from a pipe` | `save it to a file first, then run tka on that` |
| `unsupported_method` | entry, archive | 1, 3 | `compression method {method} is not supported` | `use another tool for this one` |
| `unsupported_entry` | entry | 1 | `{what} are not supported`, such as `sparse files` or `named pipes` | `use another tool for this one` |
| `corrupt` | entry, archive | 1, 3 | `the data is damaged (checksum does not match)`, or `the archive is damaged ({detail})` | `download or copy the archive again` |
| `truncated` | archive | 3 | `the archive ends too early` | `it is probably only partly downloaded. Download it again` |
| `missing_volume` | archive | 3 | `{volume} is missing` | `put all parts in one folder and run tka again` |
| `password_required` | entry, archive | 4 | `a password is needed` | `run tka in a terminal to be asked, or use --password-file or --password-stdin` |
| `wrong_password` | entry, archive | 4 | `wrong password`, or `wrong password, or the archive is damaged` | `check the password, including capital letters` |
| `limit_exceeded` | archive | 5 | `stopped: more than {value} of output`, `stopped: it expands more than {n} times, like an archive bomb`, `stopped: more than {n} entries`, `it needs {size} of memory, more than the {limit} allowed` | `if you trust it, run again with {option} none`; for memory `run again with --max-memory {size needed}` |
| `unsafe_name` | entry | 1 | `unsafe name, not extracted ({reason})` | `tka never extracts these. If you trust the archive, use another tool` |
| `unsafe_link` | entry | 1 | `link to {target} not created (it leads outside the folder)` | as above |
| `link_not_permitted` | entry | 1 | `Windows did not allow creating a symbolic link` | `turn on Developer Mode in Windows settings, or run as administrator` |
| `exists` | entry | 1 | `already exists`; `a folder with that name already exists`; `a file is in the way` | `choose with --overwrite replace, skip or rename`; for the other two `move it away, or choose another folder with -o` |
| `no_match` | run, archive | 1 | `no entry matches {pattern}`; `nothing is left after removing {n} leading folders` | `run: tka l {archive}`, see [Selecting entries](#selecting-entries); `use a smaller --strip-components` |
| `no_space` | archive | 3 | `the disk is full` | `free some space, or choose another disk with -o` |
| `io` | entry, archive | 1, 3 | `{path}: cannot {read, write, create, remove} ({system message})` | `check that you have access`, `choose another folder with -o`, or none. When it is the name that is refused: `this disk cannot hold that name. Leave the file out with -e, or use -o on a disk with another file system` |

Reasons for unsafe names: `it points outside the folder`, `it is an absolute path`, `it names a drive or device`,
`it contains a colon`, `it is a name Windows reserves`, `it ends in a dot or space`,
`it contains a character Windows does not allow`.

| Warning | Message |
|---|---|
| `trailing_data` | `ignored extra data after the end of the archive` |
| `low_space` | `this needs {size}, and {disk} has {size} free` (from declared sizes, before starting; tka carries on) |
| `unsafe_entries` | the listing and test warning in [Listing](#8-listing) |
| `merged_names` | `replaced {earlier path}: this disk takes the two names for one`, about the later entry. After a great many, the earlier one may be `an entry spelled differently` |

Warnings do not change the exit code.

Typical failures:

```console
$ tka movie.part2.rar
error: movie.part2.rar: movie.part3.rar is missing
  hint: put all parts in one folder and run tka again
Nothing was extracted from movie.part2.rar
$ tka installer.zip
error: installer.zip: not an archive
  hint: it looks like a web page. The download may have needed a login; open the link in a browser
$ tka zeros.gz
error: zeros.gz: stopped: it expands more than 1000 times, like an archive bomb
  hint: if you trust it, run again with --max-ratio none
Nothing was extracted from zeros.gz
$ tka x a.zip --ouput out
error: unknown option --ouput
  hint: did you mean --output? For all options: tka x --help
```

An archive that cannot be opened at all (kinds `not_found` to `needs_seek`) has no "Nothing was extracted" line, because
the error already says it.

### Partial failure

One bad entry never stops the others where the format allows it. Files that were completed stay. The failed one is
removed, also with `--overwrite replace`, in which case the old file is still there. In a solid block or a gzip stream,
damage ends the archive.

### Ctrl+C

The first Ctrl+C (also Ctrl+Break, SIGTERM and SIGHUP) cancels: within a second, stop, delete unfinished files, keep
finished ones, print one line and exit 130. Later archives are not started. A second Ctrl+C exits at once and may leave
an unfinished file. At a question it cancels in the same way and turns echo back on.

```console
$ tka huge.zip
^C
Stopped. 312 files were extracted to huge/ before that
```

The line goes to stderr. If nothing was written it is `Stopped. Nothing was extracted`. For `l` and `t` it is `Stopped`.

## 12. Safety

The engine enforces the rules in `docs/PLAN.md`. The command line decides only this:

**Limits.** Each is per archive and measured on real output, for every command that decodes. `--max-ratio` compares
bytes produced with compressed bytes read, and only once an archive has produced more than 1 GB, so a small, very
repetitive file is never refused. If declared sizes or counts already exceed a limit, stop before writing anything.
`none` removes a limit on purpose. Files completed before the stop stay, like any other failure.

*Why 1000:* DEFLATE cannot exceed 1032:1, so only data that is almost entirely repetition comes near it, while
overlapping-file bombs are far above it. *Why no default size limit:* any number would refuse someone's real backup. The
ratio catches bombs, and `low_space` warns about the rest.

**Unsafe names and links** have no override. The entry is refused and the rest are extracted, exit 1. A user who needs
an absolute path has other tools. `--yes` does not apply to safety.

**The download mark** (`Zone.Identifier`, `com.apple.quarantine`) is always carried over. There is no option for it. It
does not apply to `-O` or stdin.

**Hints that contain a command** quote file names with double quotes and pass them through the same function as all
names. If a name contains a control character, `"`, `$`, a backtick, `%` or `!`, the hint uses `ARCHIVE` instead, so
that nobody pastes something an archive's author wrote.

**`"` in a Windows path.** `-o "C:\my dir\"` arrives as `C:\my dir" ...` from cmd and Windows PowerShell, with the rest
of the line swallowed. A `"` can never be in a Windows path, so this is a usage error:
`hint: remove the \ before the closing quote`.

## 13. Formats

**Content decides, not the extension.** A RAR called `report.zip` just works. `-v` prints a note, and JSON has `format`.
There is no option to force a format. `.docx`, `.jar`, `.apk` and self-extracting files are opened if named explicitly.

**Not an archive.** `{guess}` comes from the first bytes:
`a web page. The download may have needed a login; open the link in a browser` (HTML), `a PDF document`,
`an empty file`, `a Git LFS pointer. Run git lfs pull`, `a program`, `a text file`. Known archive types that tka cannot
read (xz, zstd, bzip2, CAB, ISO, DMG) give `unsupported_format` with their name.

**tar.gz** is one archive. tka looks at the decompressed start, so `.tgz`, `.gz` or no extension at all make no
difference.

**Plain gzip** has one entry. Its name is the file name without `.gz`, and `.tgz` becomes `.tar`. The name stored in the
header is used only if the file has no `.gz` or `.tgz` extension or comes from stdin, and then only its last component.
If there is none, use the archive's name plus `-extracted`, or `data` for stdin. gzip itself also ignores the stored
name by default. The size is `?` in a listing, because the stored one is wrong above 4 GB. Several members are joined.
Extra data after the end is a `trailing_data` warning.

**Archives inside archives** stay as they are. Only gzip around tar is opened in one step. Opening more would surprise
people and help bombs.

**Multi-volume.** Any part may be named, and tka finds the first one: `name.part1.rar`, `name.rar` with `.r00`,
`name.7z.001`, `name.zip.001`. If several arguments are parts of the same set, as from `tka *.rar`, it is extracted
once, at the position of the first. The result line shows the name the user typed. Parts must be in the same folder. Not
available from stdin.

**macOS metadata in ZIP.** Finder adds a `__MACOSX/` folder to its ZIP files. It is useless as plain files and would
break the single-folder rule for almost every ZIP made on a Mac. So for ZIP, `x` leaves out a top-level `__MACOSX/` and
says so: `; 12 macOS metadata files left out`. `l` and `t` still include it. Any `-i` pattern that matches it brings it
back, such as `-i "**"`.

**AppleDouble files in tar and ZIP.** The tar of macOS, and `ditto` when it makes a ZIP without `--sequesterRsrc`, keep a
file's extended attributes in an AppleDouble file of its own, `._name`, beside `name`. These are left out in the same way,
with the same words and the same ways back. To be taken for one, an entry must be all of this:

- a file named `._name`,
- starting with the AppleDouble magic number and version 2, `00 05 16 07 00 02 00 00` (in a ZIP, stored or deflated, the
  two ways the Mac's tools write it),
- with its companion: `name` in the same folder. `._.` is the companion of its folder. In a tar, which is a stream, the
  companion is the entry just before or just after; in a ZIP it has an entry anywhere in the archive.

A file that only starts with `._` is extracted like any other. So is a real AppleDouble file with nothing beside it,
such as one archived on its own, because it may be all there is of that file, and an encrypted one in a ZIP, because
telling would take the password. tka reads such an entry of a tar before it decides, up to 4 MiB of it. A larger one is
left out only if `name` comes before it.

**Over 4 GB without ZIP64.** macOS, current versions included, writes such ZIPs, with offsets and sizes cut modulo 2^32.
tka reads them where every number can be recovered, and refuses an entry that stays in doubt.

**Data from a pipe in ZIP and 7z.** `zip -` and `7zz a -si` mark what they store with the mode of the pipe they read.
So an entry marked as a pipe, socket or device that has data is a file, with the permission bits it records. One without
data is refused as `unsupported_entry`.

**Not restored.** Extended attributes, from any format, as with unzip. The quarantine mark, which is passed on from the
archive, is the exception.

**Links on Windows** need Developer Mode or administrator rights. Without them each link is a `link_not_permitted` error
and the files are still extracted. tka does not copy the target instead, because the result would silently differ from
the archive.

## 14. Help, completions and man page

`-h` and `--help` print the same text. It fits 80 columns, goes to stdout and exits 0. The texts below are exact. Set
them with clap's `override_help`, and keep the two in step with a test: every option clap knows appears in the help of
its command, and the reverse. `tka help x` is `tka x --help`. `tka --version` prints `tka 0.1.0`.

### `tka --help`

```
Extract ZIP, tar, gzip, 7z and RAR archives.

Usage: tka [OPTIONS] ARCHIVE...
       tka COMMAND [OPTIONS] ...

Commands:
  x, extract     Extract archives (used when no command is given)
  l, list        Show what is inside
  t, test        Check archives for damage without extracting
  completions    Print a shell completion script
  help           Show help for a command

Common options:
  -o, --output DIR        Extract into DIR instead of the current folder
  -i, --include PATTERN   Only entries that match, such as "*.jpg"
  -y, --yes               Replace existing files without asking
  -h, --help              Show this help
  -V, --version           Show the version

Examples:
  tka photos.zip                      Extract into the current folder
  tka photos.zip -o pics              Extract into pics
  tka *.zip                           Extract several archives
  tka l photos.zip                    List the contents
  tka x photos.zip -i "2024/*.jpg"    Extract some files

An archive with more than one item at the top gets its own folder.
All options for a command: tka x --help
```

### `tka x --help`

```
Extract archives.

Usage: tka x [OPTIONS] ARCHIVE...

ARCHIVE is a file, or - to read a tar or gzip archive from stdin.

Output:
  -o, --output DIR            Extract into DIR, created if missing
                              (also -C and -d)
      --folder WHEN           Make a folder named after the archive: auto,
                              always or never. auto makes one if there is more
                              than one item at the top. With -o the default is
                              never
      --strip-components N    Drop N leading folders from each path
      --overwrite MODE        If a file exists: ask, fail, skip, replace or
                              rename. The default is ask in a terminal and
                              fail elsewhere
  -y, --yes                   The same as --overwrite replace
  -O, --stdout                Write file contents to stdout, not to disk

Selection:
  -i, --include PATTERN       Only entries that match. Can be repeated
  -e, --exclude PATTERN       Leave out entries that match. Can be repeated
      --ignore-case           Ignore case in patterns

Passwords (tka asks for one if it is running in a terminal):
      --password-file FILE    Read passwords from FILE, one per line
      --password-stdin        Read passwords from stdin, one per line

Limits (none removes a limit, except for memory):
      --max-size SIZE         Stop after this much output [default: none]
      --max-ratio N           Stop if it expands more than N times
                              [default: 1000]
      --max-entries N         Stop after N entries [default: 5000000]
      --max-memory SIZE       Memory for decoding [default: a quarter of RAM]

General:
      --threads N             Worker threads [default: one per core]
      --json                  Write one JSON object per line
  -v, --verbose               Print each entry
  -q, --quiet                 Print only warnings and errors
      --no-input              Never ask anything
      --color WHEN            auto, always or never [default: auto]
  -h, --help                  Show this help

Patterns:
  "*.jpg"        any .jpg file, in any folder
  "docs/*.md"    .md files directly in docs
  "docs/**"      everything in docs
  "/README.md"   README.md at the top only
  Put patterns in double quotes so that the shell leaves them alone.

Examples:
  tka x backup.tar.gz -o restore --strip-components 1
  tka x photos.zip -i "2024" -e "*.raw"
  tka x logs.zip -O -i "/app.log" | grep error
  curl -L https://example.com/a.tar.gz | tka x - -o a

Exit codes: 0 done, 1 some entries failed, 2 wrong usage, 3 cannot read the
archive, 4 password, 5 limit reached, 130 interrupted
```

### `tka l --help`

```
Show what is inside archives.

Usage: tka l [OPTIONS] ARCHIVE...

ARCHIVE is a file, or - to read a tar or gzip archive from stdin.

Output:
  -v, --verbose               Exact sizes, permissions, method and checksum
  -1, --names                 Print only the paths, one per line
      --json                  Write one JSON object per line
      --color WHEN            auto, always or never [default: auto]

Selection:
  -i, --include PATTERN       Only entries that match. Can be repeated
  -e, --exclude PATTERN       Leave out entries that match. Can be repeated
      --ignore-case           Ignore case in patterns

Passwords (only needed if the names are encrypted):
      --password-file FILE    Read passwords from FILE, one per line
      --password-stdin        Read passwords from stdin, one per line
      --no-input              Never ask anything

Limits (none removes a limit, except for memory):
      --max-size SIZE         Stop after this much output [default: none]
      --max-ratio N           Stop if it expands more than N times
                              [default: 1000]
      --max-entries N         Stop after N entries [default: 5000000]
      --max-memory SIZE       Memory for decoding [default: a quarter of RAM]

  -h, --help                  Show this help

Examples:
  tka l photos.zip
  tka l photos.zip -i "*.jpg"
  tka l -1 backup.tar.gz | grep conf

For patterns and exit codes: tka x --help
```

### `tka t --help`

```
Check archives for damage without extracting.

Usage: tka t [OPTIONS] ARCHIVE...

ARCHIVE is a file, or - to read a tar or gzip archive from stdin.

Selection:
  -i, --include PATTERN       Only entries that match. Can be repeated
  -e, --exclude PATTERN       Leave out entries that match. Can be repeated
      --ignore-case           Ignore case in patterns

Passwords (tka asks for one if it is running in a terminal):
      --password-file FILE    Read passwords from FILE, one per line
      --password-stdin        Read passwords from stdin, one per line

Limits (none removes a limit, except for memory):
      --max-size SIZE         Stop after this much output [default: none]
      --max-ratio N           Stop if it expands more than N times
                              [default: 1000]
      --max-entries N         Stop after N entries [default: 5000000]
      --max-memory SIZE       Memory for decoding [default: a quarter of RAM]

General:
      --threads N             Worker threads [default: one per core]
      --json                  Write one JSON object per line
  -v, --verbose               Print each entry
  -q, --quiet                 Print only warnings and errors
      --no-input              Never ask anything
      --color WHEN            auto, always or never [default: auto]
  -h, --help                  Show this help

Examples:
  tka t photos.zip
  tka t *.7z

To list an archive instead: tka l ARCHIVE
For patterns and exit codes: tka x --help
```

### `tka completions --help`

```
Print a shell completion script.

Usage: tka completions SHELL

SHELL is bash, zsh, fish, powershell or elvish.

Options:
  -h, --help    Show this help

Examples:
  tka completions bash > ~/.local/share/bash-completion/completions/tka
  tka completions fish > ~/.config/fish/completions/tka.fish
  tka completions powershell | Out-String | Invoke-Expression
```

Completions come from `clap_complete` at run time. The top level completes commands, files and the options of `x`. They
do not look inside archives.

The man page is one page, `tka(1)`, made with `clap_mangen` when packaging (phase 7) plus the sections on patterns, exit
codes, JSON and PowerShell from this document. It is not a command in the binary. It is worth having because deb
packages are expected to have one and it costs little.

## 15. Phases

Phase 1 builds the whole command line, so that phases 2 to 4 add formats and rarely touch `crates/cli`.

| Phase | Adds |
|---|---|
| 1 | Every command, option, message, JSON type and exit code here. tar, tar.gz, gzip. stdin and `-O`. Completions. Password sources and prompt, tested against the provider interface, since no format uses them yet. ZIP, 7z and RAR are recognised and give `unsupported_format` |
| 2 | ZIP: `__MACOSX`, dates without a zone, passwords per entry, declared sizes for `low_space` and early limits, `.zip.001` or a clear error |
| 3 | 7z: encrypted names, passwords that cannot be told from damage, `--max-memory` against large dictionaries, `.7z.001` |
| 4 | RAR: `.part1.rar` and `.r00` sets, `missing_volume`, encrypted names |
| 7 | Man page, installing completions |

Help and errors always describe the finished product. Phase 1 is not released on its own.

## 16. What the engine must provide

Names are free. The CLI needs each of these.

1. **Open** a path, or a forward-only reader, and get the format and list of volumes. Any volume finds the set. Failure
   separates not recognised (with a guess of what it is), recognised but unsupported, and needs seeking.
2. **List** by streaming entries: index, raw and decoded path, kind, link target, sizes, time with or without zone,
   mode, encrypted, method, CRC, and the safety verdict for this platform. That verdict comes from the same code as the
   sink uses.
3. **Selection** as a predicate on the entry, and **renaming** (strip) as a step before the sink. Both also apply to
   test.
4. **Placement:** the sink accepts "one top-level item goes here, more go in folder NAME", decides late for forward-only
   formats as in [section 4](#archives-that-can-only-be-read-forwards), and reports the final place.
5. **Conflicts:** a policy, or a callback that gets the existing file and the entry (path, size, time) and answers for
   this one or for all. Only that entry waits.
6. **Passwords:** a provider called with the archive, the entry if relevant, the attempt number, and if the last one was
   certainly wrong or only possibly. It answers with a password, "give up", or "cancel".
7. **Outcomes:** for each entry, extracted, skipped, renamed (with the path) or failed. Failures are always delivered.
   The rest is only collected if the caller asks, so the default stays fast. Totals always.
8. **Errors** that map one to one to the kinds in section 11, marked as ending the entry or the archive, with data
   (limit, value needed, volume name, method) rather than finished text.
9. **Progress counters:** compressed bytes read and their total, bytes produced and their total if known, entries
   finished.
10. **Ordered output:** extract a selection to one writer, in archive order. **Test:** the same decoding with no output,
    plus whether contents could be verified.
11. **Limits** for size, ratio (with the 1 GB start), entries and memory, applied to every decode.
12. **Cancel** from another thread, effective within a second, leaving no unfinished files.

## 17. Acceptance tests

Black-box tests of the binary unless marked "unit". Compare exit code, stdout and stderr separately, with times and
speeds masked. "tty" tests need a pseudo-terminal (ConPTY on Windows); if that is not practical in phase 1, test the
interactive code through its interface and check by hand. P is the phase.

| # | P | Given and command | Expect |
|---|---|---|---|
| 1 | 1 | `tka one-root.tar.gz` | `./root/...`, no extra folder; one result line on stdout; stderr empty; 0 |
| 2 | 1 | `tka many-roots.tar.gz` | everything in `./many-roots/`; nothing loose in the current folder |
| 3 | 1 | as 2, second top-level item is the last entry | same layout as if known from the start |
| 4 | 1 | as 3, and the first item's folder already exists with a user's file | user's file untouched and not moved |
| 5 | 1 | names start with `./`, one root | treated as one root |
| 6 | 1 | `-o out`, many roots | directly in `out/`; `out` is created |
| 7 | 1 | `-o out --folder always`, two archives | `out/a/`, `out/b/` |
| 8 | 1 | `--folder never` | loose in the current folder |
| 9 | 1 | archive without extension, many roots | folder `NAME-extracted` |
| 10 | 1 | `--strip-components 1` on 1 | contents in a folder named after the archive |
| 11 | 1 | `--strip-components 9` | `no_match`, 1, nothing created |
| 12 | 1 | empty tar | "it is empty", nothing created, 0 |
| 13 | 1 | `x`, `extract` and no command | identical results |
| 14 | 1 | no arguments | help on stderr, 2 |
| 15 | 1 | every line in the old habits table | the hint and exit code given there |
| 16 | 1 | each conflicting pair in section 2 | 2, nothing written |
| 17 | 1 | two archives, one missing | nothing extracted, 3 |
| 18 | 1 | three archives, the second damaged | first and third extracted, 3 |
| 19 | 1 | Windows: `tka *.tar` from PowerShell and cmd | all extracted in name order; no match gives 3 |
| 20 | 1 | unit: the pattern table, `**/`, `[[]`, exact path with `[`, `\` per platform | as section 3 |
| 21 | 1 | `-i` that differs in case | 1, the hint names the entry; 0 with `--ignore-case` |
| 22 | 1 | two `-i`, one matches nothing | the other is extracted, 1 |
| 23 | 1 | `-i docs -e "*.tmp"` | all of docs except `.tmp` |
| 24 | 1 | existing file, stdin not a terminal | file unchanged, others extracted, 1 |
| 25 | 1 | the same with `skip`, `replace`, `rename`, `-y` | as the table in section 5, 0 |
| 26 | 1 | `rename` when `a (1).txt` exists | `a (2).txt` |
| 27 | 1 | `replace` with an entry that turns out damaged | old file intact |
| 28 | 1 | a folder where a file should go, `-y` | `exists`, folder intact, 1 |
| 29 | 1 | tty: each answer to the question; `a` with a second archive | as section 5; asked once |
| 30 | 1 | tty with `--no-input` | no question, 1 |
| 31 | 1 | `tka - < a.tar.gz` | extracted in the current folder without an extra folder |
| 32 | 1 | `tka - < a.zip` | `needs_seek`, 3, also in phase 1 |
| 33 | 1 | `-O -i "/a.txt"`, and with two matches | exact bytes; both in archive order |
| 34 | 1 | `-O` into a reader that closes early | no message, 0 |
| 35 | 1 | `tka log.txt.gz`; the same renamed to `x` with a stored name `../../etc/y` | `log.txt`; `y` in the current folder |
| 36 | 1 | tar.gz renamed to `.zip`; HTML named `.zip`; empty file; `.xz` | extracted; the right guess for each; `unsupported_format` |
| 37 | 1 | tar.gz cut in half | finished files kept, no unfinished file, `truncated`, 3 |
| 38 | 1 | gzip with extra data at the end | extracted, warning, 0 |
| 39 | 1 | entry names with ESC, newline, U+202E, invalid UTF-8, in `x -v`, `l`, `l -1`, errors | no raw control character in any output |
| 40 | 1 | every unsafe name and link in the plan | refused with the right reason, others extracted, 1; `l --json` gives `unsafe` |
| 41 | 1 | 2 GB of zeros in gzip; again with `--max-ratio none` | 5, no file left; then 0 |
| 42 | 1 | `--max-size 1KB`, `--max-entries 2` | 5, the hint names the option |
| 43 | 1 | Ctrl+C in a large extraction | 130 in under a second, finished files complete, no unfinished file |
| 44 | 1 | `l` on 1 | exact text of the table, in a fixed time zone |
| 45 | 1 | `l`, `x`, `t` with `--json`, all success and failure cases above | every line parses, is ASCII, has exactly the keys in section 10; `start` first, `summary` last; `exit_code` is right; stderr empty |
| 46 | 1 | `l --json` piped to `ConvertFrom-Json` in Windows PowerShell 5.1, name with an accent | name intact |
| 47 | 1 | tty: `NO_COLOR=1`; with `--color always`; not a terminal | no escapes; escapes; no escapes |
| 48 | 1 | unit: the progress line at widths 200, 80, 40, 19 | never wider than width less one, parts dropped in order |
| 49 | 1 | output into a file, long extraction | no progress text |
| 50 | 1 | help for each command | exact text; at most 80 columns; same options as the parser |
| 51 | 1 | completions for each shell | not empty, accepted by the shell where installed |
| 52 | 1 | unit: password files with UTF-8, BOM, UTF-16, CRLF, spaces, empty lines | as section 6 |
| 53 | 1 | `-pSECRET`, `--password=SECRET` | 2, `SECRET` not in the output |
| 54 | 1 | `t` on a tar and a tar.gz | "no checksums"; `OK`; `verified` false and true |
| 55 | 1 | Windows: `-o "C:\my dir\"` through cmd | 2 with the quote hint |
| 56 | 1 | Windows without Developer Mode: tar with a symlink | files extracted, `link_not_permitted`, 1 |
| 57 | 2 | encrypted ZIP: no password, wrong, right through file and stdin | 4, 4, 0, 0 |
| 58 | 2 | two encrypted ZIPs, two passwords in one file | both extracted, 0 |
| 59 | 2 | tty: wrong, wrong, right; and three times wrong | 0; 4 |
| 60 | 2 | ZIP with one encrypted and one plain entry, no password | plain one extracted, 4 |
| 61 | 2 | ZIP from Finder | one folder, the note about metadata; `-i "**"` includes it |
| 62 | 2 | ZIP with one damaged entry of many | all others extracted, 1 |
| 63 | 2 | overlapping-entry bomb | refused, exit not 0, under 1 GB written |
| 64 | 3 | 7z with encrypted names: `l` without and with a password | 4; 0 |
| 65 | 3 | 7z that needs more than `--max-memory` | 5, the hint gives a value that works |
| 66 | 4 | `tka *.rar` over a set of five parts; only part 3 named | extracted once; extracted |
| 67 | 4 | set with a part missing | `missing_volume` names it, 3 |
| 68 | 4 | a RAR named `.zip` | extracted; note with `-v` |
| 69 | 1 | archive that contains a file with the archive's own name, `-y -o .` | archive intact, `exists`, 1 |
| 70 | 2 | unit: declared size above the free space | `low_space` warning, extraction continues |
| 71 | 1 | `photos.tar` with `photos/a.jpg`, then `LICENSE`; again with `Photos/` on Windows and macOS | `photos/photos/a.jpg` (or `photos/Photos/a.jpg`) and `photos/LICENSE`; no temporary item left; 0 |
| 72 | 1 | `many.tar` with `src/a.txt`, then `LICENSE`; `many/src/a.txt` exists, `src` does not | user's file unchanged, `exists` for `many/src/a.txt`, `many/LICENSE` extracted, no `src` in the current folder; 1. With `-y`: replaced, 0 |
| 73 | 1 | Windows: as 2, with a file in the first item held open without delete sharing, released after 0.5 s; then never released | the layout of 2, 0; then an `io` error that names that file, 3 |
| 74 | 1 | unit: every move fails, deleting works | archive read again, the layout of 2, counts not doubled, 0 |

## 18. Rejected

| Idea | Why not |
|---|---|
| `tka a.zip` lists or asks | People extract far more often than they list. Asking slows everyone |
| Later arguments are entry names (unzip, 7z) | Breaks `tka *.zip` in Unix shells |
| Always make a folder | `project/project/`. The rule in [section 4](#4-where-output-goes) is also unar's default |
| `--password VALUE`, `TKA_PASSWORD` | Visible to other processes, history and logs |
| Accepting `tka xf` | `t` would mean two things. A hint teaches it once |
| `-f`, `--force` | tar users type `-f ARCHIVE` by habit, and it would silently overwrite |
| `@listfile` | `@` is special in PowerShell. Repeat `-i`; reconsider if someone needs thousands |
| Flat extraction (7z `e`, unzip `-j`) | Causes clashes; `--strip-components` covers most uses. Can be added later |
| A config file or default options in the environment | Scripts would behave differently on each machine |
| A pager, `--tree`, sorting of listings | Listings stream. Use `less`, `sort` or the desktop app |
| JSON progress events | No reader yet; can be added without breaking anything |
| Keeping damaged files (unrar `-kb`) | Contradicts safety rule 8 |
| Allowing unsafe names, or changing them into safe ones | The first defeats the tool. The second is a good later addition for Linux archives with names such as `aux.c` |
| Reading ZIP from stdin through a temporary file | Worth doing later if asked for. It needs a place, a limit and cleanup |
| Taskbar progress, sounds, notifications | Not needed to be pleasant |

## 19. Sources

Read or tested on 2026-12-29.

| Fact | Source |
|---|---|
| unar makes a folder only if there is more than one top-level item; asks before overwriting if possible, otherwise skips | [unar(1)](https://manpages.debian.org/bookworm/unar/unar.1.en.html) |
| 7-Zip: `-o{dir}`, `-o*` for a folder per archive, does its own wildcard matching, exit codes 0, 1, 2, 7, 8, 255 | [-o](https://7-zip.opensource.jp/chm/cmdline/switches/output_dir.htm), [syntax](https://7-zip.opensource.jp/chm/cmdline/syntax.htm), [exit codes](https://7-zip.opensource.jp/chm/cmdline/exit_codes.htm) (copies of the 7-Zip manual) |
| 7-Zip asks before overwriting: Yes, No, Always, Skip, Quit | [e command](https://7-zip.opensource.jp/chm/cmdline/commands/extract.htm) |
| unzip asks by default; `-P` is called insecure in its own manual; tries one password on later entries; exit codes 11, 80, 81, 82 | [unzip(1)](https://manpages.debian.org/bookworm/unzip/unzip.1.en.html) |
| unrar: `x`, `l`, `t`, `p`, `-o+`, `-kb`; expects the first volume to be named | [unrar(1)](https://manpages.ubuntu.com/manpages/noble/man1/unrar-nonfree.1.html) |
| tar: `--strip-components`, `--keep-old-files`, `--one-top-level`, `-O`; exit 2 for fatal errors | [tar(1)](https://manpages.debian.org/bookworm/tar/tar.1.en.html) |
| `tar -xk` reports each existing file, carries on and exits 2; a member that is not found also exits 2 | tested, GNU tar 1.35 |
| bsdtar silently leaves out paths with too few components to strip | [bsdtar(1)](https://man.freebsd.org/cgi/man.cgi?query=bsdtar) |
| Expand-Archive makes a folder named after the archive, `-DestinationPath` is used directly, and it does not overwrite by default | [Expand-Archive](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.archive/expand-archive?view=powershell-7.5) |
| gzip ignores the stored name by default when decompressing, and warns about extra data at the end | [gzip(1)](https://manpages.debian.org/bookworm/gzip/gzip.1.en.html) |
| PowerShell and cmd on Windows pass `*.txt` unchanged; cmd also passes single quotes | tested, PowerShell 7.6.11, Windows PowerShell 5.1, cmd |
| `-o "C:\my dir\"` swallows the next arguments in Windows PowerShell 5.1 and cmd, but not in 7.6 | tested; rule in [Parsing C command-line arguments](https://learn.microsoft.com/en-us/cpp/c-language/parsing-c-command-line-arguments?view=msvc-170) |
| PowerShell before 7.4 turns a program's binary output into text | [about_Pipelines](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_pipelines?view=powershell-7.5) |
| Windows PowerShell 5.1 pipes to programs as ASCII | tested; [about_Preference_Variables](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_preference_variables?view=powershell-5.1) |
| `ConvertFrom-Json` reads one object per line in 5.1 and 7.6 | tested |
| Rust's stdout on a Windows console takes UTF-8 | [std::io::stdout](https://doc.rust-lang.org/std/io/fn.stdout.html) |
| `NO_COLOR` applies if set and not empty; command-line options override it | [no-color.org](https://no-color.org/) |
| Secrets should not come from options or environment variables; ask only on a terminal; `--no-input` | [clig.dev](https://clig.dev/) |
| DEFLATE cannot exceed 1032:1 | [zlib technical details](https://zlib.net/zlib_tech.html) |
| Symbolic links without elevation need Developer Mode | [CreateSymbolicLinkW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-createsymboliclinkw) |
| ripgrep exits 0 when its output is closed early | [ripgrep source](https://github.com/BurntSushi/ripgrep/blob/master/crates/core/main.rs) |
| clap: `override_help`; completions for bash, zsh, fish, PowerShell and Elvish; man pages | [clap](https://docs.rs/clap/latest/clap/struct.Command.html), [clap_complete](https://docs.rs/clap_complete/latest/clap_complete/), [clap_mangen](https://docs.rs/clap_mangen/latest/clap_mangen/) |
| No crate `tka` or `tinker-archive-cli`, no Homebrew formula `tka` | crates.io and formulae.brew.sh |
