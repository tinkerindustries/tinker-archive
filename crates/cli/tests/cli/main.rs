//! The acceptance tests of `docs/design/cli.md`, section 17: black-box runs of
//! the `tka` binary. Each name starts with the row it answers. Rows marked
//! "unit" there are tested beside the code, under the same names.

mod extract;
mod grammar;
mod harness;
mod interrupt;
mod output;
#[cfg(feature = "rar")]
mod rar;
mod sevenz;
#[cfg(unix)]
mod tty;
mod zip;
