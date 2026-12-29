//! ZIP: what extracts, what is refused, and what a lying archive does.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use common::*;
use engine::{
    Destination, Entry, EntryKind, ErrorKind, Format, JobContext, Outcome, Overwrite, Password,
    PasswordProvider, PasswordReply, PasswordRequest, Rejection, Selection, SinkOptions, Warning,
};
use tinker_archive_testkit::zip::{self, Member, Zip};

/// Every method the builder can write.
const METHODS: [u16; 7] = [
    zip::STORED,
    zip::DEFLATE,
    zip::DEFLATE64,
    zip::BZIP2,
    zip::LZMA,
    zip::ZSTD,
    zip::XZ,
];

/// Larger than what is always decoded in one step.
const BIG: usize = (1 << 20) + (1 << 16);

/// A budget too small to decode [`BIG`] deflate data in one step, so that it is
/// streamed.
const TIGHT: u64 = 2 << 20;

/// Budgets that between them take both ways of decoding.
const BUDGETS: [u64; 2] = [1 << 30, TIGHT];

/// Data that compresses, but not to nothing.
fn text(length: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    let mut out = Vec::with_capacity(length + 8);
    while out.len() < length {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        out.extend_from_slice(&b"abcdefgh"[..1 + (state % 8) as usize]);
        out.push((state >> 24) as u8 % 16 + b'A');
    }
    out.truncate(length);
    out
}

fn with_password(password: &str) -> JobContext {
    JobContext::new().with_password_provider(Arc::new(Password::new(password)))
}

fn run(fixture: &Fixture, bytes: &[u8], job: &JobContext) -> Outcome {
    let path = fixture.archive("a.zip", bytes);
    fixture.run_with(&path, job, |_| {})
}

fn entries(path: &Path) -> Vec<Entry> {
    let job = JobContext::new();
    let mut archive = engine::open(path, &job).unwrap();
    let mut entries = Vec::new();
    archive
        .list(&job, &mut |entry| {
            entries.push(entry.clone());
            ControlFlow::Continue(())
        })
        .unwrap();
    entries
}

fn open_error(bytes: &[u8]) -> ErrorKind {
    let fixture = Fixture::new();
    let path = fixture.archive("a.zip", bytes);
    match engine::open(&path, &JobContext::new()) {
        Ok(_) => panic!("it opened"),
        Err(e) => e.kind(),
    }
}

fn assert_file(fixture: &Fixture, name: &str, data: &[u8]) {
    let found = fs::read(fixture.out().join(name)).unwrap();
    assert!(found == data, "{name}: {} bytes differ", found.len());
}

#[test]
fn every_method_at_every_size() {
    for method in METHODS {
        let mut zip = Zip::new();
        let files = [
            ("empty", Vec::new()),
            ("one", b"x".to_vec()),
            ("text", text(100_000)),
            ("big", text(BIG)),
        ];
        for (name, data) in &files {
            zip = zip.member(Member::new(name).data(data).method(method));
        }
        let bytes = zip.finish();
        let budgets: &[u64] = match method {
            zip::STORED | zip::DEFLATE => &BUDGETS,
            _ => &[1 << 30],
        };
        for &budget in budgets {
            let fixture = Fixture::new();
            let job = JobContext::new().with_memory_budget(budget);
            let outcome = run(&fixture, &bytes, &job);
            assert!(outcome.is_success(), "method {method}: {outcome:?}");
            for (name, data) in &files {
                assert_file(&fixture, name, data);
            }
        }
    }
}

#[test]
fn every_kind_of_encryption() {
    let small = text(5000);
    let big = text(BIG);
    for method in [zip::STORED, zip::DEFLATE, zip::ZSTD] {
        let member = |name: &str, data: &[u8]| Member::new(name).data(data).method(method);
        let zip = Zip::new()
            .member(member("crypto", &small).zipcrypto("pässword"))
            .member(member("crypto-big", &big).zipcrypto("pässword"))
            .member(member("crypto-empty", b"").zipcrypto("pässword"))
            .member(
                member("crypto-descriptor", &small)
                    .flags(zip::DESCRIPTOR)
                    .zipcrypto("pässword"),
            )
            .member(member("aes128", &small).aes("pässword", 1, 1))
            .member(member("aes192", &small).aes("pässword", 2, 2))
            .member(member("aes256", &small).aes("pässword", 3, 2))
            .member(member("aes-big-1", &big).aes("pässword", 3, 1))
            .member(member("aes-big-2", &big).aes("pässword", 3, 2))
            .member(member("aes-empty", b"").aes("pässword", 3, 2));
        let bytes = zip.finish();
        // Zstandard wants more than the tight budget for its window.
        let budgets: &[u64] = match method {
            zip::ZSTD => &[1 << 30],
            _ => &BUDGETS,
        };
        for &budget in budgets {
            let fixture = Fixture::new();
            let job = with_password("pässword").with_memory_budget(budget);
            let outcome = run(&fixture, &bytes, &job);
            assert!(outcome.is_success(), "method {method}: {outcome:?}");
            for name in ["crypto", "crypto-descriptor", "aes128", "aes192", "aes256"] {
                assert_file(&fixture, name, &small);
            }
            for name in ["crypto-big", "aes-big-1", "aes-big-2"] {
                assert_file(&fixture, name, &big);
            }
            for name in ["crypto-empty", "aes-empty"] {
                assert_file(&fixture, name, b"");
            }
        }
    }
}

#[test]
fn no_password_and_the_wrong_one() {
    let zip = Zip::new()
        .member(Member::new("old").data("secret").zipcrypto("right"))
        .member(
            Member::new("new")
                .data(text(BIG))
                .method(zip::DEFLATE)
                .aes("right", 3, 2),
        )
        .file("plain", "open")
        .finish();
    for (job, kind) in [
        (JobContext::new(), ErrorKind::PasswordRequired),
        (with_password("wrong"), ErrorKind::WrongPassword),
    ] {
        let fixture = Fixture::new();
        fixture.existing("old", "mine");
        let path = fixture.archive("a.zip", &zip);
        let outcome = fixture.run_with(&path, &job, |o| o.overwrite = Overwrite::Replace);
        assert!(outcome.error.is_none(), "{outcome:?}");
        assert_eq!(failures(&outcome), [("old", kind), ("new", kind)]);
        // The plain entry is extracted, and nothing else is touched.
        assert_eq!(fixture.names(), ["old", "plain"]);
        assert_eq!(fixture.read("old"), "mine");
    }
}

/// The entry asked about, the attempt and why the last one failed.
type Asked = (Option<String>, u32, Option<Rejection>);

/// Answers from a list, and records what it was asked.
struct Script {
    answers: Mutex<Vec<&'static str>>,
    asked: Mutex<Vec<Asked>>,
}

impl Script {
    fn new(answers: &[&'static str]) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.to_vec()),
            asked: Mutex::default(),
        })
    }
}

impl PasswordProvider for Script {
    fn password(&self, request: &PasswordRequest<'_>) -> PasswordReply {
        self.asked.lock().unwrap().push((
            request.entry.map(str::to_owned),
            request.attempt,
            request.previous,
        ));
        let mut answers = self.answers.lock().unwrap();
        if answers.is_empty() {
            PasswordReply::GiveUp
        } else {
            PasswordReply::Password(Password::new(answers.remove(0)))
        }
    }
}

#[test]
fn entries_with_different_passwords_are_asked_for_once_each() {
    let zip = Zip::new()
        .member(Member::new("a").data("1").zipcrypto("first"))
        .member(Member::new("b").data("2").zipcrypto("first"))
        .member(Member::new("c").data("3").aes("second", 3, 2))
        .member(Member::new("d").data("4").zipcrypto("first"))
        .finish();
    let script = Script::new(&["nope", "first", "second"]);
    let job = JobContext::new()
        .with_threads(1)
        .with_password_provider(script.clone());
    let fixture = Fixture::new();
    let outcome = run(&fixture, &zip, &job);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.names(), ["a", "b", "c", "d"]);
    let asked = script.asked.lock().unwrap();
    let names: Vec<_> = asked.iter().map(|a| a.0.as_deref().unwrap()).collect();
    assert_eq!(names, ["a", "a", "c"]);
    assert_eq!(asked[1].2, Some(Rejection::Wrong));
}

#[test]
fn many_wrong_passwords_never_get_an_old_cipher_entry_accepted() {
    // One in 256 passes the header check, and only decoding shows it up.
    let zip = Zip::new()
        .member(
            Member::new("a")
                .data(text(1000))
                .method(zip::DEFLATE)
                .zipcrypto("right"),
        )
        .finish();
    let wrong: Vec<&'static str> = (0..2000)
        .map(|i| &*Box::leak(format!("wrong{i}").into_boxed_str()))
        .chain(["right"])
        .collect();
    let fixture = Fixture::new();
    let job = JobContext::new().with_password_provider(Script::new(&wrong));
    let outcome = run(&fixture, &zip, &job);
    assert!(outcome.is_success(), "{outcome:?}");
    assert_file(&fixture, "a", &text(1000));
}

/// Damages one byte of the first place `needle` appears.
fn flip(bytes: &[u8], needle: &[u8]) -> Vec<u8> {
    let at = bytes
        .windows(needle.len())
        .position(|w| w == needle)
        .unwrap();
    let mut bytes = bytes.to_vec();
    bytes[at + needle.len() / 2] ^= 0x40;
    bytes
}

#[test]
fn damaged_data_fails_its_entry_alone_and_leaves_no_file() {
    for data in [text(1000), text(BIG)] {
        let stored = Zip::new()
            .file("before", "b")
            .file("bad", &data)
            .file("after", "a")
            .finish();
        let fixture = Fixture::new();
        let outcome = run(&fixture, &flip(&stored, &data[..64]), &JobContext::new());
        assert_eq!(failures(&outcome), [("bad", ErrorKind::Corrupt)]);
        assert_eq!(fixture.names(), ["after", "before"]);

        // The same for compressed data, however it is decoded.
        let deflated = Zip::new()
            .file("before", "b")
            .deflated("bad", &data)
            .file("after", "a")
            .finish();
        let at = 2 * 30 + "before".len() + "bbad".len() + 100;
        let mut deflated = deflated;
        deflated[at] ^= 0x40;
        for budget in BUDGETS {
            let fixture = Fixture::new();
            let job = JobContext::new().with_memory_budget(budget);
            let outcome = run(&fixture, &deflated, &job);
            assert_eq!(failures(&outcome), [("bad", ErrorKind::Corrupt)]);
            assert_eq!(fixture.names(), ["after", "before"]);
        }
    }
}

#[test]
fn a_wrong_crc_is_caught_before_the_entry_is_finished() {
    for data in [text(1000), text(BIG)] {
        for method in METHODS {
            for (password, budget) in [(None, 1 << 30), (Some("pw"), 1 << 30), (None, TIGHT)] {
                if budget == TIGHT && !matches!(method, zip::STORED | zip::DEFLATE) {
                    continue;
                }
                let mut member = Member::new("f").data(&data).method(method).claimed_crc(1);
                if let Some(password) = password {
                    member = member.aes(password, 3, 1);
                }
                let fixture = Fixture::new();
                fixture.existing("f", "old");
                let path = fixture.archive("a.zip", &Zip::new().member(member).finish());
                let job = with_password("pw").with_memory_budget(budget);
                let outcome = fixture.run_with(&path, &job, |o| {
                    o.overwrite = Overwrite::Replace;
                });
                assert_eq!(
                    failures(&outcome),
                    [("f", ErrorKind::Corrupt)],
                    "method {method}"
                );
                assert_eq!(fixture.names(), ["f"]);
                assert_eq!(fixture.read("f"), "old");
            }
        }
    }
}

#[test]
fn a_changed_byte_of_aes_data_fails_the_authentication() {
    for data in [text(1000), text(BIG)] {
        let zip = Zip::new()
            .member(Member::new("f").data(&data).aes("pw", 3, 2))
            .finish();
        // The middle of the encrypted data, which has no CRC to give it away.
        let mut bad = zip.clone();
        let at = 30 + 1 + 11 + 16 + 2 + data.len() / 2;
        bad[at] ^= 1;
        let fixture = Fixture::new();
        let outcome = run(&fixture, &bad, &with_password("pw"));
        assert_eq!(failures(&outcome), [("f", ErrorKind::Corrupt)]);
        assert!(fixture.names().is_empty());
    }
}

#[test]
fn sizes_that_lie_are_caught() {
    for data in [text(1000), text(BIG)] {
        let real = data.len() as u64;
        for method in [zip::STORED, zip::DEFLATE, zip::BZIP2, zip::LZMA] {
            for claimed in [0, real - 1, real + 1, real * 3] {
                let zip = Zip::new()
                    .member(
                        Member::new("f")
                            .data(&data)
                            .method(method)
                            .claimed_size(claimed),
                    )
                    .file("g", "g")
                    .finish();
                let budgets: &[u64] = match method {
                    zip::DEFLATE => &BUDGETS,
                    _ => &[1 << 30],
                };
                for &budget in budgets {
                    let fixture = Fixture::new();
                    let job = JobContext::new().with_memory_budget(budget);
                    let outcome = run(&fixture, &zip, &job);
                    assert_eq!(
                        failures(&outcome),
                        [("f", ErrorKind::Corrupt)],
                        "method {method}, {claimed} for {real}"
                    );
                    assert_eq!(fixture.names(), ["g"]);
                }
            }
        }
        // More compressed data than there is before the next entry.
        let zip = Zip::new()
            .member(Member::new("f").data(&data).claimed_packed(real + 1))
            .file("g", "g")
            .finish();
        let fixture = Fixture::new();
        let outcome = run(&fixture, &zip, &JobContext::new());
        assert_eq!(failures(&outcome), [("f", ErrorKind::Corrupt)]);
    }
}

#[test]
fn an_absurd_size_stops_the_archive_before_anything_is_allocated() {
    for claimed in [1 << 40, u64::MAX - 1] {
        let zip = Zip::new()
            .member(
                Member::new("f")
                    .data("x")
                    .method(zip::DEFLATE)
                    .claimed_size(claimed)
                    .zip64(),
            )
            .finish();
        let fixture = Fixture::new();
        let outcome = run(&fixture, &zip, &JobContext::new());
        assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
        assert!(fixture.names().is_empty());
    }
}

/// A local header, data and central records put together by hand, for archives
/// the builder cannot write.
fn raw_central(name: &str, crc: u32, packed: u32, size: u32, offset: u32) -> Vec<u8> {
    let mut out = b"PK\x01\x02".to_vec();
    for value in [20u16, 20, 0, 8, 0, 0] {
        out.extend(value.to_le_bytes());
    }
    for value in [crc, packed, size] {
        out.extend(value.to_le_bytes());
    }
    out.extend((name.len() as u16).to_le_bytes());
    out.extend([0; 12]);
    out.extend(offset.to_le_bytes());
    out.extend(name.as_bytes());
    out
}

fn raw_end(entries: u16, size: u32, offset: u32) -> Vec<u8> {
    let mut out = b"PK\x05\x06".to_vec();
    for value in [0, 0, entries, entries] {
        out.extend(u16::to_le_bytes(value));
    }
    out.extend(size.to_le_bytes());
    out.extend(offset.to_le_bytes());
    out.extend([0, 0]);
    out
}

#[test]
fn entries_that_share_data_are_refused() {
    let data = text(100_000);
    let zip = Zip::new().deflated("a", &data).finish();
    // The same local header listed several times: the simplest overlap bomb.
    let end = zip.len() - 22;
    let size = u32::from_le_bytes(zip[end + 12..end + 16].try_into().unwrap());
    let offset = u32::from_le_bytes(zip[end + 16..end + 20].try_into().unwrap());
    let record = &zip[offset as usize..end];
    let mut bomb = zip[..offset as usize].to_vec();
    for &name in b"abc" {
        let mut record = record.to_vec();
        record[46] = name;
        bomb.extend(record);
    }
    bomb.extend(raw_end(3, size * 3, offset));

    let fixture = Fixture::new();
    let outcome = run(&fixture, &bomb, &JobContext::new());
    assert_eq!(
        failures(&outcome),
        [
            ("a", ErrorKind::Corrupt),
            ("b", ErrorKind::Corrupt),
            ("c", ErrorKind::Corrupt)
        ]
    );
    assert!(fixture.names().is_empty());
}

#[test]
fn an_entry_whose_data_holds_the_next_header_is_refused() {
    // The "better zip bomb": one entry's data reaches over the following ones.
    let inner = Zip::new().deflated("b", text(1000)).finish();
    let inner_local = &inner[..inner.len() - 22 - 47];
    let header_a = {
        let outer = Zip::new().file("a", inner_local).finish();
        outer[..31].to_vec()
    };
    let mut bytes = header_a;
    let b_offset = bytes.len() as u32;
    bytes.extend_from_slice(inner_local);
    let directory_offset = bytes.len() as u32;
    let mut directory = raw_central(
        "a",
        zip::crc32(inner_local),
        inner_local.len() as u32,
        inner_local.len() as u32,
        0,
    );
    directory[10] = 0;
    let b = &inner[inner_local.len()..inner.len() - 22];
    let mut b = b.to_vec();
    b[42..46].copy_from_slice(&b_offset.to_le_bytes());
    directory.extend(b);
    let size = directory.len() as u32;
    bytes.extend(directory);
    bytes.extend(raw_end(2, size, directory_offset));

    let fixture = Fixture::new();
    let outcome = run(&fixture, &bytes, &JobContext::new());
    assert_eq!(failures(&outcome), [("a", ErrorKind::Corrupt)]);
    assert_eq!(fixture.names(), ["b"]);
}

#[test]
fn the_central_directory_wins_over_the_local_header() {
    let zip = Zip::new()
        .member(
            Member::new("real.txt")
                .data("data")
                .method(zip::DEFLATE)
                .local_name("other.exe")
                .local_method(zip::STORED),
        )
        .finish();
    let fixture = Fixture::new();
    let outcome = run(&fixture, &zip, &JobContext::new());
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.tree()["real.txt"], file("data"));
}

#[test]
fn data_descriptors_need_no_reading() {
    for zip64 in [false, true] {
        let mut member = Member::new("a")
            .data(text(5000))
            .method(zip::DEFLATE)
            .flags(zip::DESCRIPTOR);
        if zip64 {
            member = member.zip64();
        }
        let bytes = Zip::new().member(member).file("b", "b").finish();
        let fixture = Fixture::new();
        let outcome = run(&fixture, &bytes, &JobContext::new());
        assert!(outcome.is_success(), "{outcome:?}");
        assert_file(&fixture, "a", &text(5000));
    }
}

#[test]
fn zip64_records_are_read() {
    let zip = Zip::new()
        .member(Member::new("a").data("aaa").zip64())
        .member(
            Member::new("b")
                .data(text(4000))
                .method(zip::DEFLATE)
                .zip64(),
        )
        .zip64_end();
    for bytes in [
        zip.finish(),
        zip.clone().prefix(vec![7; 1000]).finish(),
        zip.clone().comment("with a comment").finish(),
    ] {
        let fixture = Fixture::new();
        let outcome = run(&fixture, &bytes, &JobContext::new());
        assert!(outcome.is_success(), "{outcome:?}");
        assert_eq!(fixture.read("a"), "aaa");
        assert_file(&fixture, "b", &text(4000));
    }
}

#[test]
fn a_missing_zip64_value_fails_the_entry() {
    let zip = Zip::new()
        .member(
            Member::new("a")
                .data("aaa")
                .claimed_size(u64::from(u32::MAX)),
        )
        .file("b", "b")
        .finish();
    // The builder writes the field for a value that large; rename it away.
    let written = zip::field(1, &u64::from(u32::MAX).to_le_bytes());
    let at = zip
        .windows(written.len())
        .rposition(|w| w == written)
        .unwrap();
    let mut zip = zip;
    zip[at] = 9;
    let fixture = Fixture::new();
    let path = fixture.archive("a.zip", &zip);
    // The size left behind is the marker itself, 4 GiB.
    let outcome = fixture.run_with(&path, &JobContext::new(), |o| o.limits.max_ratio = None);
    assert_eq!(failures(&outcome), [("a", ErrorKind::Corrupt)]);
    assert_eq!(fixture.names(), ["b"]);
}

#[test]
fn more_than_65535_entries() {
    let mut zip = Zip::new().zip64_end();
    for i in 0..70_000 {
        zip = zip.dir(format!("d{i}"));
    }
    for bytes in [zip.finish(), {
        // And as written without ZIP64, the count cut to 16 bits.
        let mut plain = Zip::new();
        for i in 0..70_000 {
            plain = plain.dir(format!("d{i}"));
        }
        plain.finish()
    }] {
        let fixture = Fixture::new();
        let path = fixture.archive("a.zip", &bytes);
        assert_eq!(entries(&path).len(), 70_000);
    }
}

#[test]
fn a_count_that_does_not_match_the_directory_is_damage() {
    let zip = Zip::new().file("a", "a").file("b", "b").claimed_count(3);
    assert_eq!(open_error(&zip.finish()), ErrorKind::Corrupt);
}

#[test]
fn a_cut_off_or_broken_archive_is_named_for_what_it_is() {
    let zip = Zip::new().deflated("a", text(10_000)).finish();
    assert_eq!(open_error(&zip[..zip.len() / 2]), ErrorKind::Truncated);
    assert_eq!(open_error(&zip[..zip.len() - 1]), ErrorKind::Truncated);
    let mut broken = zip.clone();
    let directory = broken.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    broken[directory + 28] = 0xff;
    assert_eq!(open_error(&broken), ErrorKind::Corrupt);
}

#[test]
fn unsupported_methods_are_reported_for_their_entry() {
    let zip = Zip::new()
        .member(Member::new("ppmd").data("x").method(98))
        .member(Member::new("odd").data("x").method(77))
        .member(
            Member::new("strong")
                .data("x")
                .flags(zip::ENCRYPTED | 1 << 6),
        )
        .file("fine", "x")
        .finish();
    let fixture = Fixture::new();
    fixture.existing("ppmd", "mine");
    let path = fixture.archive("a.zip", &zip);
    let outcome = fixture.run_with(&path, &JobContext::new(), |o| {
        o.overwrite = Overwrite::Replace;
    });
    let messages: Vec<String> = outcome
        .report
        .failures
        .iter()
        .map(|f| f.error.to_string())
        .collect();
    assert_eq!(
        messages,
        [
            "compression method ppmd is not supported",
            "compression method method 77 is not supported",
            "compression method pkware-strong-encryption is not supported",
        ]
    );
    assert_eq!(fixture.names(), ["fine", "ppmd"]);
    assert_eq!(fixture.read("ppmd"), "mine");
}

#[test]
fn names_are_decoded_as_stored() {
    let zip = Zip::new()
        // CP437 from DOS.
        .member(Member::new(b"caf\x82").made_by(zip::DOS))
        // Flagged UTF-8.
        .member(Member::new("né").made_by(zip::DOS).flags(zip::UTF8))
        // The Unicode path field.
        .member(
            Member::new("plain")
                .made_by(zip::DOS)
                .extra(0x7075, zip::unicode_path(b"plain", "ünï")),
        )
        // Unflagged UTF-8 from Unix, as the macOS Archive Utility writes.
        .member(Member::new("π"))
        // Backslashes from Windows.
        .member(Member::new(br"win\inner").made_by(zip::DOS))
        .finish();
    let fixture = Fixture::new();
    let outcome = run(&fixture, &zip, &JobContext::new());
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(
        fixture.names(),
        ["café", "né", "win", "win/inner", "ünï", "π"]
    );
}

#[test]
fn unsafe_names_are_refused() {
    let zip = Zip::new()
        .file("../up", "x")
        .file("/root", "x")
        .member(Member::new(br"..\dos").made_by(zip::DOS))
        .member(Member::new("a").extra(0x7075, zip::unicode_path(b"a", "../sneaky")))
        .symlink("link", "../../outside")
        .file("fine", "x")
        .finish();
    let fixture = Fixture::new();
    let outcome = run(&fixture, &zip, &JobContext::new());
    assert_eq!(outcome.report.failed, 5, "{outcome:?}");
    assert_eq!(fixture.names(), ["fine"]);
    fixture.assert_contained();
}

#[test]
fn folders_modes_and_times() {
    let zip = Zip::new()
        .dir("d")
        .member(
            Member::new("d/run")
                .data("x")
                .mode(0o104_755)
                .extra(0x5455, zip::timestamp(1_000_000_000)),
        )
        .member(
            Member::new("d/ntfs")
                .data("x")
                .made_by(zip::DOS)
                .external(0x20)
                .extra(0x000a, zip::ntfs_times(133_000_000_000_000_000)),
        )
        .member(Member::new("d/dos").data("x").made_by(zip::DOS).external(0))
        // A folder only the attributes say is one.
        .member(Member::new("d/sub").made_by(zip::DOS).external(0x10))
        .finish();
    let fixture = Fixture::new();
    let path = fixture.archive("a.zip", &zip);
    let listed = entries(&path);
    assert_eq!(listed[0].kind, EntryKind::Directory);
    assert_eq!(listed[1].unix_mode, Some(0o4755));
    assert_eq!(listed[2].unix_mode, None);
    assert_eq!(listed[4].kind, EntryKind::Directory);
    assert!(listed[1].civil_modified.is_none() && listed[2].civil_modified.is_none());
    let civil = listed[3].civil_modified.unwrap();
    assert_eq!(
        (civil.year, civil.month, civil.day, civil.hour, civil.minute),
        (2023, 11, 14, 22, 13)
    );

    let outcome = fixture.run(&path);
    assert!(outcome.is_success(), "{outcome:?}");
    let modified = |name: &str| {
        fs::metadata(fixture.out().join(name))
            .unwrap()
            .modified()
            .unwrap()
    };
    let unix = |seconds| UNIX_EPOCH + Duration::from_secs(seconds);
    assert_eq!(modified("d/run"), unix(1_000_000_000));
    assert_eq!(modified("d/ntfs"), unix(1_655_526_400));
    assert_eq!(modified("d/dos"), listed[3].modified.unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(fixture.out().join("d/run"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7000, 0, "setuid is stripped");
        assert_eq!(mode & 0o100, 0o100);
    }
}

#[test]
fn symbolic_links_are_read_from_their_data() {
    for password in [None, Some("pw")] {
        let mut link = Member::new("link").data("target").mode(0o120_777);
        if let Some(password) = password {
            link = link.aes(password, 3, 2);
        }
        let zip = Zip::new().file("target", "t").member(link).finish();
        let fixture = Fixture::new();
        let path = fixture.archive("a.zip", &zip);
        let shown = match &entries(&path)[1].kind {
            EntryKind::Symlink(target) => target.as_str().to_owned(),
            other => panic!("{other:?}"),
        };
        // Listing asks for no password.
        assert_eq!(
            shown,
            if password.is_some() {
                "(encrypted)"
            } else {
                "target"
            }
        );
        if !symlinks_work() {
            return skip("symbolic links cannot be made here");
        }
        let outcome = fixture.run_with(&path, &with_password("pw"), |_| {});
        assert!(outcome.is_success(), "{outcome:?}");
        assert_eq!(fixture.tree()["link"], Node::Link("target".into()));
    }
}

#[test]
fn special_files_and_unreadable_links_fail_alone() {
    let zip = Zip::new()
        .member(Member::new("pipe").mode(0o010_644))
        .member(Member::new("long").data(vec![b'a'; 40_000]).mode(0o120_777))
        .member(
            Member::new("damaged")
                .data("target")
                .mode(0o120_777)
                .claimed_crc(3),
        )
        .file("fine", "x")
        .finish();
    let fixture = Fixture::new();
    let outcome = run(&fixture, &zip, &JobContext::new());
    assert_eq!(
        failures(&outcome),
        [
            ("pipe", ErrorKind::UnsupportedEntry),
            ("long", ErrorKind::UnsupportedEntry),
            ("damaged", ErrorKind::Corrupt),
        ]
    );
    assert_eq!(fixture.names(), ["fine"]);
}

/// What `zip -` writes is marked with the mode of the pipe it read. A device or
/// socket mark on an entry with data means no more than that.
#[test]
fn data_marked_as_a_pipe_or_device_is_a_file() {
    let marked = [
        ("pipe", 0o010_600),
        ("character", 0o020_640),
        ("block", 0o060_660),
        ("socket", 0o140_700),
    ];
    let data = text(500);
    let mut zip = Zip::new();
    for (name, mode) in marked {
        for method in [zip::STORED, zip::DEFLATE] {
            let member = |name: String| Member::new(name).mode(mode).method(method);
            zip = zip
                .member(member(format!("{name}-{method}")).data(&data))
                // Deflated, nothing still takes two bytes.
                .member(member(format!("{name}-{method}-empty")));
        }
    }
    let fixture = Fixture::new();
    let path = fixture.archive("a.zip", &zip.finish());

    let listed = entries(&path);
    assert_eq!(listed.len(), 16);
    for (entry, (_, mode)) in listed.chunks(4).zip(marked) {
        for pair in entry.chunks(2) {
            assert_eq!(pair[0].kind, EntryKind::File, "{}", pair[0].path.as_str());
            assert_eq!(pair[0].size, Some(500));
            assert_eq!(pair[0].unix_mode, Some(mode & 0o777));
            assert!(matches!(pair[1].kind, EntryKind::Other(_)), "{:?}", pair[1]);
        }
    }
    let empties: Vec<(&str, ErrorKind)> = listed
        .iter()
        .skip(1)
        .step_by(2)
        .map(|entry| (entry.path.as_str(), ErrorKind::UnsupportedEntry))
        .collect();

    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    let options = SinkOptions::for_archive(archive.as_ref());
    let tested = engine::test(archive.as_mut(), &Selection::All, options, &job);
    assert_eq!(failures(&tested), empties);
    assert_eq!(tested.report.files, 8);

    let outcome = fixture.run(&path);
    assert_eq!(failures(&outcome), empties);
    assert_eq!(outcome.report.files, 8);
    assert_eq!(fixture.names().len(), 8);
    for entry in listed.iter().step_by(2) {
        let out = fixture.out().join(entry.path.as_str());
        assert_eq!(fs::read(&out).unwrap(), data, "{}", out.display());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&out).unwrap().permissions().mode();
            // The umask may take from the group and others.
            assert_eq!(Some(mode & 0o700), entry.unix_mode.map(|m| m & 0o700));
        }
    }
}

#[test]
fn data_in_front_is_skipped_over() {
    let zip = Zip::new().deflated("a", text(3000)).file("b", "b");
    let stub = [b"MZ".as_slice(), &vec![0x90; 70_000]].concat();
    let signed = |mut bytes: Vec<u8>| {
        bytes.extend(vec![0x30; 4000]);
        bytes
    };
    for (name, bytes, trailing) in [
        ("sfx.exe", zip.clone().prefix(&stub).finish(), false),
        (
            "adjusted.exe",
            zip.clone().prefix(&stub).adjust_offsets().finish(),
            false,
        ),
        (
            "signed.exe",
            signed(zip.clone().prefix(&stub).finish()),
            true,
        ),
        (
            "script.run",
            zip.clone().prefix("#!/bin/sh\nexit\n").finish(),
            false,
        ),
        ("padded.zip", signed(zip.clone().finish()), true),
    ] {
        let fixture = Fixture::new();
        let path = fixture.archive(name, &bytes);
        let job = JobContext::new();
        assert_eq!(engine::detect(&path).unwrap(), Format::Zip, "{name}");
        let outcome = fixture.run_with(&path, &job, |_| {});
        assert!(outcome.is_success(), "{name}: {outcome:?}");
        assert_file(&fixture, "a", &text(3000));
        assert_eq!(
            job.take_warnings().contains(&Warning::TrailingData),
            trailing,
            "{name}"
        );
    }
}

#[test]
fn a_comment_cannot_replace_the_archive() {
    let fake = Zip::new().file("fake.txt", "fake").finish();
    let marks = b"PK\x05\x06 PK\x01\x02 PK\x06\x07 PK\x06\x06";
    for comment in [
        fake.clone(),
        [b"note ".as_slice(), &fake].concat(),
        // An empty archive's end record.
        raw_end(0, 0, 0),
        marks.to_vec(),
        [fake.as_slice(), marks].concat(),
    ] {
        let zip = Zip::new()
            .file("real.txt", "real")
            .comment(comment)
            .finish();
        let fixture = Fixture::new();
        let outcome = run(&fixture, &zip, &JobContext::new());
        assert!(outcome.is_success(), "{outcome:?}");
        assert_eq!(fixture.names(), ["real.txt"]);
    }
}

#[test]
fn an_empty_archive() {
    for bytes in [
        Zip::new().finish(),
        Zip::new().comment("nothing here").finish(),
        Zip::new().zip64_end().finish(),
    ] {
        let fixture = Fixture::new();
        let outcome = run(&fixture, &bytes, &JobContext::new());
        assert!(outcome.is_success(), "{outcome:?}");
        assert!(fixture.names().is_empty());
    }
}

fn split(bytes: &[u8], size: usize) -> Vec<&[u8]> {
    bytes.chunks(size).collect()
}

#[test]
fn numbered_parts_are_one_archive() {
    let data = text(50_000);
    let zip = Zip::new().deflated("a", &data).file("b", &data).finish();
    let fixture = Fixture::new();
    let parts = split(&zip, 9_999);
    for (i, part) in parts.iter().enumerate() {
        fixture.archive(&format!("x.zip.{:03}", i + 1), part);
    }
    // Any part finds the set.
    for number in [1, 2, parts.len()] {
        let path = fixture.root().join(format!("in/x.zip.{number:03}"));
        let job = JobContext::new();
        let archive = engine::open(&path, &job).unwrap();
        assert_eq!(archive.volumes().len(), parts.len());
        assert_eq!(archive.input_size(), Some(zip.len() as u64));
        assert!(archive.path().unwrap().ends_with("x.zip.001"));
    }
    let outcome = fixture.run_with(
        &fixture.root().join("in/x.zip.002"),
        &JobContext::new(),
        |_| {},
    );
    assert!(outcome.is_success(), "{outcome:?}");
    assert_file(&fixture, "a", &data);
    assert_file(&fixture, "b", &data);

    // Without the last part, with a gap, and without the first.
    for gone in [parts.len(), 3, 1] {
        fs::remove_file(fixture.root().join(format!("in/x.zip.{gone:03}"))).unwrap();
        let path = fixture.root().join("in/x.zip.002");
        let error = engine::open(&path, &JobContext::new()).err().unwrap();
        assert_eq!(error.to_string(), format!("x.zip.{gone:03} is missing"));
    }
}

#[test]
fn z01_sets_are_read_across_parts() {
    let data = text(50_000);
    let zip = Zip::new()
        .deflated("a", &data)
        .file("b", &data)
        .file("c", "c");
    let parts = zip.spanned(12_000);
    assert!(parts.len() > 3, "{}", parts.len());
    let fixture = Fixture::new();
    let (last, numbered) = parts.split_last().unwrap();
    for (i, part) in numbered.iter().enumerate() {
        fixture.archive(&format!("x.z{:02}", i + 1), part);
    }
    fixture.archive("x.zip", last);
    for name in ["in/x.zip", "in/x.z01", "in/x.z03"] {
        let path = fixture.root().join(name);
        let job = JobContext::new();
        let archive = engine::open(&path, &job).unwrap();
        assert_eq!(archive.volumes().len(), parts.len(), "{name}");
        assert!(archive.path().unwrap().ends_with("x.z01"));
    }
    let outcome = fixture.run(&fixture.root().join("in/x.zip"));
    assert!(outcome.is_success(), "{outcome:?}");
    assert_file(&fixture, "a", &data);
    assert_file(&fixture, "b", &data);

    fs::remove_file(fixture.root().join("in/x.z02")).unwrap();
    let error = engine::open(&fixture.root().join("in/x.zip"), &JobContext::new())
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "x.z02 is missing");
    fs::remove_file(fixture.root().join("in/x.zip")).unwrap();
    for name in ["in/x.z01", "in/x.z03"] {
        let error = engine::open(&fixture.root().join(name), &JobContext::new())
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "x.zip is missing", "{name}");
    }
}

#[test]
fn the_parts_of_the_archive_are_never_replaced() {
    let zip = Zip::new().file("x.zip.002", "overwritten").finish();
    let fixture = Fixture::new();
    fs::create_dir(fixture.out()).unwrap();
    for (i, part) in split(&zip, 40).iter().enumerate() {
        fs::write(fixture.out().join(format!("x.zip.{:03}", i + 1)), part).unwrap();
    }
    let outcome = fixture.overwriting(&fixture.out().join("x.zip.001"), Overwrite::Replace);
    assert_eq!(failures(&outcome), [("x.zip.002", ErrorKind::Exists)]);
}

/// Extracts with the automatic layout.
fn auto(fixture: &Fixture, bytes: &[u8], selection: &Selection, keep: bool) -> Outcome {
    let path = fixture.archive("finder.zip", bytes);
    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    let mut options = SinkOptions::for_archive(archive.as_ref());
    if keep {
        options.skip_macos_metadata = false;
    }
    let destination = Destination::Auto {
        base: fixture.out(),
        folder: "finder".into(),
    };
    engine::extract(archive.as_mut(), &destination, selection, options, &job)
}

#[test]
fn macos_metadata_is_left_out_unless_asked_for() {
    let zip = Zip::new()
        .dir("photos")
        .file("photos/a.jpg", "a")
        .dir("__MACOSX")
        .dir("__MACOSX/photos")
        .file("__MACOSX/photos/._a.jpg", "meta")
        .file("__MACOSX/._photos", "meta")
        .finish();

    let fixture = Fixture::new();
    let outcome = auto(&fixture, &zip, &Selection::All, false);
    assert!(outcome.is_success(), "{outcome:?}");
    // One item at the top, so no folder of its own.
    assert_eq!(fixture.names(), ["photos", "photos/a.jpg"]);
    assert_eq!(outcome.report.metadata_skipped, 2);
    assert_eq!(outcome.report.files, 1);

    let fixture = Fixture::new();
    let outcome = auto(&fixture, &zip, &Selection::All, true);
    assert_eq!(outcome.report.metadata_skipped, 0);
    assert_eq!(outcome.report.files, 3);
    assert!(
        fixture
            .out()
            .join("finder/__MACOSX/photos/._a.jpg")
            .exists()
    );

    // Testing and listing see everything.
    let path = fixture.archive("finder.zip", &zip);
    assert_eq!(entries(&path).len(), 6);
    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    let options = SinkOptions::for_archive(archive.as_ref());
    let outcome = engine::test(archive.as_mut(), &Selection::All, options, &job);
    assert_eq!(outcome.report.files, 3);

    // Only a folder, and only at the top.
    let zip = Zip::new()
        .file("__MACOSX", "a file")
        .file("deeper/__MACOSX/x", "x")
        .finish();
    let fixture = Fixture::new();
    let outcome = auto(&fixture, &zip, &Selection::All, false);
    assert_eq!(outcome.report.metadata_skipped, 0);
    assert_eq!(outcome.report.files, 2);
}

#[test]
fn only_the_selected_entries_are_read() {
    let zip = Zip::new()
        .member(Member::new("secret").data("s").zipcrypto("pw"))
        .member(Member::new("broken").data("b").claimed_crc(1))
        .file("wanted", "w")
        .finish();
    let fixture = Fixture::new();
    let path = fixture.archive("a.zip", &zip);
    let job = JobContext::new();
    let mut archive = engine::open(&path, &job).unwrap();
    let options = SinkOptions::for_archive(archive.as_ref());
    let outcome = engine::extract(
        archive.as_mut(),
        &Destination::Folder(fixture.out()),
        &Selection::Indices(BTreeSet::from([2])),
        options,
        &job,
    );
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(fixture.names(), ["wanted"]);
    let progress = job.progress().snapshot();
    assert_eq!((progress.entries_total, progress.entries_done), (1, 1));
    assert_eq!((progress.output_total, progress.output_done), (1, 1));
}

/// Many files, a few of them large, in folders.
fn tree_of_files() -> (Zip, Vec<(String, Vec<u8>)>) {
    let mut zip = Zip::new();
    let mut files = Vec::new();
    for i in 0..600 {
        let size = if i % 97 == 0 { BIG } else { i * 7 };
        let name = format!("d{}/f{i}", i % 13);
        let data = text(size);
        let method = if i % 3 == 0 {
            zip::STORED
        } else {
            zip::DEFLATE
        };
        zip = zip.member(Member::new(&name).data(&data).method(method));
        files.push((name, data));
    }
    (zip, files)
}

#[test]
fn any_number_of_threads_and_any_budget_give_the_same_files() {
    let (zip, files) = tree_of_files();
    let bytes = zip.finish();
    for (threads, budget) in [(1, 1 << 30), (8, 1 << 30), (8, 6 << 20), (64, 1 << 20)] {
        let fixture = Fixture::new();
        let job = JobContext::new()
            .with_threads(threads)
            .with_memory_budget(budget);
        let outcome = run(&fixture, &bytes, &job);
        assert!(outcome.is_success(), "{threads} threads: {outcome:?}");
        assert_eq!(outcome.report.files, files.len() as u64);
        for (name, data) in &files {
            assert_file(&fixture, name, data);
        }
        assert_eq!(job.memory().available(), job.memory().total());
    }
}

#[test]
fn entries_with_one_name_follow_the_policy_in_archive_order() {
    let mut zip = Zip::new();
    for i in 0..200 {
        zip = zip.file(format!("same{}", i % 2), format!("{i}"));
    }
    let bytes = zip.finish();
    let job = JobContext::new().with_threads(8);
    for (policy, first) in [
        (Overwrite::Replace, "198"),
        (Overwrite::Skip, "0"),
        (Overwrite::Rename, "0"),
    ] {
        let fixture = Fixture::new();
        let path = fixture.archive("a.zip", &bytes);
        let outcome = fixture.run_with(&path, &job, |o| o.overwrite = policy.clone());
        assert!(outcome.is_success(), "{policy:?}: {outcome:?}");
        assert_eq!(fixture.read("same0"), first, "{policy:?}");
        if matches!(policy, Overwrite::Rename) {
            assert_eq!(fixture.read("same0 (99)"), "198");
        }
    }
}

#[test]
fn a_dictionary_larger_than_the_budget_is_a_limit() {
    // An LZMA entry that claims a 1 GiB dictionary for 1 GiB of output.
    let mut packed = vec![9, 20, 5, 0, 0x5d];
    packed.extend((1u32 << 30).to_le_bytes());
    packed.extend([0; 100]);
    let zip = Zip::new()
        .member(
            Member::new("a")
                .method(zip::LZMA)
                .packed(packed)
                .claimed_size(1 << 30)
                .zip64(),
        )
        .finish();
    let fixture = Fixture::new();
    let job = JobContext::new().with_memory_budget(64 << 20);
    let path = fixture.archive("a.zip", &zip);
    let outcome = fixture.run_with(&path, &job, |o| o.limits.max_ratio = None);
    assert!(
        matches!(
            outcome.error,
            Some(engine::Error::LimitExceeded(engine::Limit::Memory { .. }))
        ),
        "{outcome:?}"
    );
    assert!(fixture.names().is_empty());
}

#[test]
fn a_directory_larger_than_the_budget_is_a_limit() {
    let mut zip = Zip::new();
    for i in 0..1000 {
        zip = zip.file(format!("file-{i}"), "");
    }
    let fixture = Fixture::new();
    let path = fixture.archive("a.zip", &zip.finish());
    let job = JobContext::new().with_memory_budget(10_000);
    let error = engine::open(&path, &job).err().unwrap();
    assert_eq!(error.kind(), ErrorKind::LimitExceeded);
}

/// Cancels once some output has been written.
struct CancelAfter(engine::CancelToken, AtomicUsize);

impl engine::Observer for CancelAfter {
    fn entry(&self, _: &engine::EntryEvent<'_>) {
        if self.1.fetch_add(1, Ordering::Relaxed) == 20 {
            self.0.cancel();
        }
    }

    fn wants_all(&self) -> bool {
        true
    }
}

#[test]
fn cancelling_leaves_only_finished_files() {
    let (zip, files) = tree_of_files();
    let fixture = Fixture::new();
    let path = fixture.archive("a.zip", &zip.finish());
    let job = JobContext::new().with_threads(8);
    let observer = Arc::new(CancelAfter(job.cancel_token().clone(), AtomicUsize::new(0)));
    let outcome = fixture.run_with(&path, &job, |o| o.observer = Some(observer));
    assert_eq!(error_kind(&outcome), Some(ErrorKind::Cancelled));
    assert!(outcome.report.files < files.len() as u64);
    let found = fixture.tree();
    for (name, node) in &found {
        if let Node::File(data) = node {
            let (_, expected) = files.iter().find(|(n, _)| n == name).unwrap();
            assert_eq!(data, expected, "{name}");
        }
    }
}

/// Damage anywhere must give an error or different names, never a panic or a
/// hang.
#[test]
fn no_damage_makes_it_panic() {
    let data = text(3000);
    let mut zip = Zip::new().dir("d");
    for (i, method) in METHODS.into_iter().enumerate() {
        zip = zip.member(Member::new(format!("d/m{i}")).data(&data).method(method));
    }
    let original = zip
        .member(Member::new("c").data(&data).zipcrypto("pw"))
        .member(
            Member::new("x")
                .data(&data)
                .method(zip::DEFLATE)
                .aes("pw", 3, 1),
        )
        .symlink("l", "d/m0")
        .member(Member::new("z").data("z").zip64())
        .zip64_end()
        .comment("comment")
        .finish();

    let fixture = Fixture::new();
    let path = fixture.root().join("in/a.zip");
    let mut state = 0x9e37_79b9_u64;
    let mut random = |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below as u64) as usize
    };
    // Fewer without optimisation; `--release` gives it a longer run.
    let rounds = if cfg!(debug_assertions) { 600 } else { 20_000 };
    for round in 0..rounds {
        let mut bytes = original.clone();
        for _ in 0..1 + round % 4 {
            let at = random(bytes.len());
            let width = [2, 4, 8][random(3)].min(bytes.len() - at);
            match random(7) {
                0 => bytes[at] ^= 1 << random(8),
                1 => bytes[at] = random(256) as u8,
                // Whole fields at their limits.
                2 => bytes[at..at + width].fill(0xff),
                3 => bytes[at..at + width].fill(0),
                4 => bytes[at] = bytes[at].wrapping_add(1),
                5 => bytes[at] = bytes[at].wrapping_sub(1),
                // One part of the archive over another.
                _ => {
                    let from = random(bytes.len() - width + 1);
                    bytes.copy_within(from..from + width, at);
                }
            }
        }
        if round % 10 == 9 {
            bytes.truncate(random(bytes.len()));
        }
        fs::write(&path, &bytes).unwrap();
        let job = with_password("pw")
            .with_threads(2)
            .with_memory_budget(64 << 20);
        let Ok(mut archive) = engine::open(&path, &job) else {
            continue;
        };
        let _ = archive.list(&job, &mut |_| ControlFlow::Continue(()));
        let mut options = SinkOptions::for_archive(archive.as_ref());
        options.limits.max_total_bytes = Some(1 << 24);
        let _ = engine::test(archive.as_mut(), &Selection::All, options, &job);
    }
}

#[test]
fn declared_sizes_over_the_free_space_warn_and_carry_on() {
    let zip = Zip::new()
        .file("honest", "h")
        .member(Member::new("huge").data("x").claimed_size(1 << 55).zip64())
        .finish();
    let fixture = Fixture::new();
    let path = fixture.archive("a.zip", &zip);
    let job = JobContext::new();
    let outcome = fixture.run_with(&path, &job, |o| o.limits.max_ratio = None);
    assert!(outcome.error.is_none(), "{outcome:?}");
    assert_eq!(failures(&outcome), [("huge", ErrorKind::Corrupt)]);
    assert_eq!(fixture.names(), ["honest"]);
    let warnings = job.take_warnings();
    assert!(
        matches!(warnings[..], [Warning::LowSpace { needed, free }] if needed > free),
        "{warnings:?}"
    );
}

#[test]
fn declared_sizes_over_a_limit_write_nothing() {
    let zip = Zip::new()
        .file("a", "aaaa")
        .file("b", "bbbb")
        .file("c", "cccc")
        .finish();
    for adjust in [
        (|o: &mut SinkOptions| o.limits.max_total_bytes = Some(11)) as fn(&mut SinkOptions),
        |o| o.limits.max_entries = Some(2),
    ] {
        let fixture = Fixture::new();
        let path = fixture.archive("a.zip", &zip);
        let outcome = fixture.run_with(&path, &JobContext::new(), adjust);
        assert_eq!(error_kind(&outcome), Some(ErrorKind::LimitExceeded));
        assert!(fixture.names().is_empty());
    }
}

/// The same, aimed at the compressed data, where the decoders are.
#[test]
fn no_damaged_data_makes_a_decoder_panic() {
    let data = text(3000);
    let rounds = if cfg!(debug_assertions) { 150 } else { 20_000 };
    let fixture = Fixture::new();
    let path = fixture.root().join("in/a.zip");
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below as u64) as usize
    };
    for method in METHODS {
        let original = Zip::new()
            .member(Member::new("f").data(&data).method(method))
            .finish();
        let start = 30 + "f".len();
        let length = zip::compress(method, &data).len();
        for round in 0..rounds {
            let mut bytes = original.clone();
            for _ in 0..1 + round % 6 {
                // Half of the damage to the first bytes, where the headers of
                // the compressed formats are.
                let within = if random(2) == 0 {
                    length.min(32)
                } else {
                    length
                };
                let at = start + random(within);
                match random(3) {
                    0 => bytes[at] ^= 1 << random(8),
                    1 => bytes[at] = 0xff,
                    _ => bytes[at] = random(256) as u8,
                }
            }
            fs::write(&path, &bytes).unwrap();
            let job = JobContext::new()
                .with_threads(1)
                .with_memory_budget(64 << 20);
            let mut archive = engine::open(&path, &job).unwrap();
            let options = SinkOptions::for_archive(archive.as_ref());
            let _ = engine::test(archive.as_mut(), &Selection::All, options, &job);
        }
    }
}
