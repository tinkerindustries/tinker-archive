//! The help texts, exactly as in section 14 of `docs/design/cli.md`. A test
//! holds them to it.

pub const TOP: &str = r#"Extract ZIP, tar, gzip, 7z and RAR archives.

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
"#;

pub const EXTRACT: &str = r#"Extract archives.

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
"#;

pub const LIST: &str = r#"Show what is inside archives.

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
"#;

pub const TEST: &str = r#"Check archives for damage without extracting.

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
"#;

pub const COMPLETIONS: &str = r#"Print a shell completion script.

Usage: tka completions SHELL

SHELL is bash, zsh, fish, powershell or elvish.

Options:
  -h, --help    Show this help

Examples:
  tka completions bash > ~/.local/share/bash-completion/completions/tka
  tka completions fish > ~/.config/fish/completions/tka.fish
  tka completions powershell | Out-String | Invoke-Expression
"#;
