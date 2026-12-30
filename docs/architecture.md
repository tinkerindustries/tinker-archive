# Writing a backend

A backend turns one archive format into entries and bytes. It never creates a file: everything it extracts goes through
the `Sink`, which holds the safety rules, the overwrite policy, metadata and limits. `formats/tar` is the model for a
stream, and the doc comments in `crates/core` give the details.

## Where your code goes

| Phase | Backend | Test fixtures | Dependencies |
|---|---|---|---|
| 2 | `crates/core/src/formats/zip/` | `crates/testkit/src/zip.rs` | under the "Phase 2" comment in both `Cargo.toml` |
| 3 | `crates/core/src/formats/sevenz.rs` | `crates/testkit/src/sevenz.rs` | under "Phase 3" |
| 4 | `crates/core/src/formats/rar.rs` | `crates/testkit/src/rar.rs` | under "Phase 4" |

Each may become a directory. They are already registered in `formats/mod.rs` and probed by `detect.rs`, and now return
`Error::UnsupportedFormat`. Fill in `probe_unmarked` if archives with data in front (self-extractors) should be found.

## The two traits

`Backend::open(path, format, job)` returns a `Box<dyn Archive>`. Read only what listing needs. `path` may be any volume of
a split set: find the first, and report every part from `volumes()`, so that none of them can be overwritten. Leave
`open_stream` alone unless the format can be read without seeking.

`Archive`:

| Method | What it must do |
|---|---|
| `format`, `path`, `volumes`, `input_size` | Say what is open. `input_size` is the bytes of all volumes: the ratio limit uses it |
| `lists_cheaply` | `true` if listing reads an index. Then the layout is planned from a first listing. ZIP, 7z and RAR: `true` |
| `verifies_content` | `false` only if a successful test proves nothing about contents |
| `list(job, visit)` | Call `visit` for each entry in archive order until it returns `Break`. It may be called again |
| `list_sizes(job, visit)` | Optional. As `list`, leaving out what would have to be decoded, such as 7z link targets |
| `extract(job, selection, sink)` | Claim the selected entries, write them, return `Err` only for what ends the archive |

`list` and `extract` must give the same entries with the same `index`, counted from 0 in archive order. Fill in every
`Entry` field the format has; `civil_modified` is for times stored without a zone. Names are `EntryPath::from_bytes`, or
`EntryPath::decoded(raw, text)` when the format says how they are encoded. A kind that cannot be created is
`EntryKind::Other("plural name")`. Do not filter unsafe names: the sink does.

## Feeding the sink

Every entry goes through two steps.

1. `sink.claim(&entry)`, **in archive order**, for each entry with `selection.contains(&entry)`. It checks the path and
   fixes the entry's place. `Ok(None)` means there is nothing to do (refused and recorded, or left out). `Err` means stop.
2. `sink.open(ticket)` (or `pipeline.open`) gives an `EntryWriter`. Write with `write_chunk`, `copy_from` or
   `std::io::Write`, then call `finish()`. Directories and links are done by `open` then `finish`, with no data. If
   `wants_data()` is false, skip the data if that is cheap.

The limits have to see the whole archive, not only what is selected. For an entry the selection leaves out, call
`sink.pass_over()`. Wherever data is decoded only to get past it, as in a solid block or a compressed stream, call
`sink.discard(bytes)` first. That covers unselected entries, and claimed ones whose writer did not want the data.

A writer dropped without `finish()` removes its file. `sink.reject(ticket, error)` fails an entry that cannot be decoded
at all, without creating anything. Links are made later, by `finish` on the sink, which the caller of your backend does.

### One decoder, many files

For a stream (tar, a solid 7z block, solid RAR), decode on one thread and let writer threads create and close files:

```rust
sink.pipelined(|pipeline| {
    while let Some(entry) = next_entry()? {
        if !selection.contains(&entry) {
            sink.pass_over()?;
            sink.discard(entry.size.unwrap_or(0))?;   // getting past it decodes it
            continue;
        }
        let Some(ticket) = sink.claim(&entry)? else { continue };   // discard here too
        let mut output = pipeline.open(ticket)?;
        if output.wants_data() {
            if let Err(e) = output.copy_from(&mut data)? {
                return Err(Error::from_read(e, path));   // a damaged stream ends the archive
            }
        }
        output.finish()?;
    }
    Ok(())
})
```

`copy_from` returns two layers. The outer `Result` is the job's own (cancelled, limit, disk full): pass it up. The inner
one is your reader's error: turn it into an `Error` with `Error::from_read`, then either return it, if what follows is
lost too, or give it to `output.fail(error)`, if only this entry is.

### Several workers, each writing whole files

For independent entries (ZIP) or blocks (7z, non-solid RAR), claim everything first and hand the tickets out with
`schedule::run_ordered`:

```rust
let mut items = Vec::new();
for entry in wanted_entries {
    if let Some(ticket) = sink.claim(&entry)? {
        items.push((entry, ticket));
    }
}
schedule::run_ordered(job.threads(), items, |(entry, ticket)| {
    let mut output = sink.open(ticket)?;
    ...
    output.finish()
})
```

The rule that prevents deadlock: **each item holds a consecutive run of tickets, items are in ticket order, and a thread
opens its tickets in order, finishing one before the next.** `open` may block until an earlier entry with a clashing name
is done. Do not use rayon or your own queue that could reorder items. `Sink::open` and `Pipeline::open` are both safe
from several threads under the same rule. On macOS `open` also holds a small file back until fewer than 4 are being
written (`sink/gate.rs`), so there the rule matters whatever the names are. A decoder that uses threads of its own (multithreaded LZMA2) takes them out of
`job.threads()`.

## Memory

`job.memory()` is one budget for the job. Reserve what a decoder will use, above a few megabytes, before allocating it:
`let _held = job.memory().reserve(bytes, job.cancel_token())?;`. It waits for other holders, and fails with
`LimitExceeded(Limit::Memory)` if `bytes` is more than the whole budget. Sizes from headers are untrusted: check them
against the budget, never allocate from them directly. Never hold one reservation while waiting for another, and reserve
before calling `pipelined`, which takes its buffers (at most a quarter of what is left) from the same budget.

What stays for as long as the archive is open, such as its index, is taken with `hold` rather than `try_reserve`. Jobs of
one pool share a budget, and could otherwise wait for each other's indexes for ever.

## Progress and cancellation

Start `list` and `extract` with `job.progress().start(input_size)`. Read the archive through `InputReader`, which counts
`input_done` (the ratio limit needs it) and fails once the job is cancelled. Set `entries_total`, and `output_total` if
the index gives sizes. The sink counts output and finished entries.

Cancellation then mostly takes care of itself: reads fail, and `claim`, `write_chunk` and `copy_from` return
`Error::Cancelled`. A loop that does none of those for more than a moment calls `job.check_cancelled()?`.

## Passwords

```rust
let key = job.unlock(path, Some(entry.path.as_str()), |password| {
    Ok(match derive_and_check(password.expose()) {
        Some(key) => Trial::Opened(key),
        None => Trial::Rejected(Rejection::Wrong),
    })
})?;
```

Use `None` for the entry when the headers are encrypted (this may be in `open`). Passwords already offered in this job
are tried first, whether or not they worked then; then the provider is asked, one question at a time however many
workers need it. Report `Rejection::MaybeWrong`
when the format cannot tell a wrong password from damage. The error is `PasswordRequired` or `WrongPassword`: for one
entry, `reject` it and carry on; for headers, return it. Never put a password in an error or a log.

## Errors

Where an error goes is its scope. Recorded in the sink (`reject`, `fail`) it ends one entry and the rest carry on;
returned from `extract` it ends the archive. `Error::Cancelled` is never counted against an entry. Use the typed
variants: `UnsupportedMethod`, `Corrupt(Damage::Checksum)`, `Error::corrupt(detail)`, `Truncated`, `MissingVolume`,
`LimitExceeded`. No panics on any input, and no `unwrap` on anything read from the archive. Data that fails its checksum
must reach `fail`, not `finish`: check before finishing.

## Testing

Build archives in your testkit module (tests may create archives; shipped code never does). Extract with
`engine::open` and `engine::extract`, as `crates/core/tests` does. The safety rules are already tested through tar; test
what your format adds: its own way of storing names, links and sizes, damaged and truncated input, and lies in headers.
A test that needs an external tool returns through `tinker_archive_testkit::skip` when the tool is missing.

`tests/app.rs`, `discard.rs` and `jobs.rs` test what a front end that stays open relies on. The parts that depend on the
format run once for each entry of `KINDS` in `tests/common/formats.rs`: add yours there. RAR archives may not be
created, so `app_rar.rs` tries the same on the samples.

A backend gets placement, the journal, resuming and pooled jobs from the sink and the job context, with duties that are
easy to miss:

- `list` must still work after an `extract` or an earlier `list` that was stopped part-way.
- An entry's `index` must not change from one pass to the next, because a resumed job skips what it has finished by index.
- `Entry::dos_attributes` is set only for what was packed on Windows or DOS; the sink restores read-only and hidden.
- `Entry::macos_metadata` marks what `x` leaves out unless asked. What a backend counts ahead of extracting, such as
  `output_total`, leaves out the entries for which `sink.skips` is true.

## What a front end that stays open gets

| Need | Where |
|---|---|
| Say beforehand where things will go | `TopItems`: fill it from a listing, then ask for `placement` |
| Never merge with what is there | `Destination::Unused` |
| Count clashes, check the destination | `clashes`, `check_destination` |
| Extract from one folder of the archive | `SinkOptions::relative_to` |
| Undo, or continue after a stop | `Journal`, in `SinkOptions::journal`; then `discard`, on a worker thread. `created` never waits for it |
| Lift one limit for one run | `Limits::lifted` |
| Run several jobs | `JobPool::admit`; `JobContext::again` for a retry that keeps the passwords |
| Drag out | extract into `Staging::path` |
| Names to show and to suggest | `archive_name`, `next_free_name`, `display_name` |

**Placement** has one implementation. `plan_entry` turns an entry into the names it would create, and `TopItems` turns
those into the name in the base folder. The preview and the sink both call them. For a stream the sink cannot know
whether there will be a second item, so it writes the first under its free name and moves it into the folder if a second
appears. The top name is claimed by creating it, so two jobs cannot both take it.

**The journal** holds a record of each file, link and folder the job made, with the file system's identity for it and,
for files, a CRC-32. `discard` deletes a record's path only if what is there now is what was recorded, was made rather
than replaced, and is listed by its folder under exactly that name. Folders go only when empty. Anything else is kept and
reported. A disk that ignores case may keep a name's earlier spelling when the job writes it again under another, so the
record takes the spelling the folder lists. Without a journal the sink keeps nothing for each file. A job is continued
only while the archive's files are the same ones, of the same size and modification time.

**Pooled jobs** share a `MemoryBudget` and divide the threads. A job waiting for a password or a conflict answer gives up
its place and stops counting against the budget, so it cannot hold up another.


## Threat model

The sink defends against hostile archives, including links already in the destination. Its checks are by path, so they do
not defend against another process changing the destination while extraction runs.
