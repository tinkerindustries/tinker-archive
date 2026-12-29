//! Where passwords come from: earlier archives, a file or stdin, the prompt.

use std::io::Read;
use std::sync::{Arc, Mutex, MutexGuard};

use tinker_archive_core::{Password, PasswordProvider, PasswordReply, PasswordRequest};
use zeroize::Zeroizing;

use crate::ask::Ask;
use crate::text::safe;

/// Most bytes of passwords read from a file or stdin.
const LIMIT: u64 = 64 * 1024;

/// Reads the whole of `source` as one password per line.
pub fn read_list(source: impl Read) -> Result<Vec<Password>, String> {
    let mut bytes = Zeroizing::new(Vec::new());
    source
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot be read ({e})"))?;
    if bytes.len() as u64 > LIMIT {
        return Err("is larger than 64 KB".to_owned());
    }
    let text = Zeroizing::new(decode(&bytes).ok_or("is not UTF-8 or UTF-16 text")?);
    let list: Vec<Password> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.is_empty())
        .map(Password::new)
        .collect();
    if list.is_empty() {
        return Err("holds no password".to_owned());
    }
    Ok(list)
}

/// UTF-8, or UTF-16 if it starts with that mark, which `>` in Windows
/// PowerShell writes.
fn decode(bytes: &[u8]) -> Option<String> {
    let utf16 = |rest: &[u8], order: fn([u8; 2]) -> u16| {
        let (pairs, odd) = rest.as_chunks::<2>();
        if !odd.is_empty() {
            return None;
        }
        let units = Zeroizing::new(pairs.iter().map(|&pair| order(pair)).collect::<Vec<_>>());
        String::from_utf16(&units).ok()
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => std::str::from_utf8(rest).ok().map(str::to_owned),
        _ => std::str::from_utf8(bytes).ok().map(str::to_owned),
    }
}

/// Times the prompt asks for one archive.
const PROMPTS: u32 = 3;

#[derive(Default)]
struct State {
    offered: Vec<Password>,
    prompts: u32,
    accepted: bool,
    declined: bool,
}

/// The passwords for one archive.
pub struct Provider {
    /// What has worked so far in this run.
    pub remembered: Arc<Mutex<Vec<Password>>>,
    pub list: Arc<Vec<Password>>,
    /// `None` when nobody can be asked.
    pub ask: Option<Arc<dyn Ask>>,
    /// The archive as typed.
    pub name: String,
    state: Mutex<State>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Provider {
    pub fn new(
        remembered: Arc<Mutex<Vec<Password>>>,
        list: Arc<Vec<Password>>,
        ask: Option<Arc<dyn Ask>>,
        name: String,
    ) -> Self {
        Self {
            remembered,
            list,
            ask,
            name,
            state: Mutex::default(),
        }
    }

    /// Whether the person answered with nothing, to give up on this archive.
    pub fn declined(&self) -> bool {
        lock(&self.state).declined
    }
}

impl PasswordProvider for Provider {
    fn password(&self, request: &PasswordRequest<'_>) -> PasswordReply {
        let mut state = lock(&self.state);
        let known = lock(&self.remembered)
            .iter()
            .chain(self.list.iter())
            .find(|password| !state.offered.contains(password))
            .cloned();
        if let Some(password) = known {
            state.offered.push(password.clone());
            return PasswordReply::Password(password);
        }
        let Some(ask) = &self.ask else {
            return PasswordReply::GiveUp;
        };
        if state.prompts == PROMPTS {
            return PasswordReply::GiveUp;
        }
        state.prompts += 1;
        let question = match request.entry {
            _ if state.prompts > 1 => {
                format!(
                    "Wrong password. Try again ({} of {PROMPTS}): ",
                    state.prompts
                )
            }
            // A second password for one archive: say which entry wants it.
            Some(entry) if state.accepted => {
                format!("Password for {} in {}: ", safe(entry), self.name)
            }
            _ => format!("Password for {}: ", self.name),
        };
        match ask.ask(&question, true) {
            Some(line) if line.is_empty() => {
                state.declined = true;
                PasswordReply::GiveUp
            }
            Some(line) => {
                let password = Password::new(line.as_str());
                state.offered.push(password.clone());
                PasswordReply::Password(password)
            }
            None => PasswordReply::Cancel,
        }
    }

    fn accepted(&self, password: &Password) {
        let mut remembered = lock(&self.remembered);
        if !remembered.contains(password) {
            remembered.push(password.clone());
        }
        let mut state = lock(&self.state);
        state.accepted = true;
        // The next entry that needs another password gets three tries too.
        state.prompts = 0;
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::ask::tests::Script;

    fn list(bytes: &[u8]) -> Result<Vec<String>, String> {
        read_list(bytes).map(|list| list.iter().map(|p| p.expose().to_owned()).collect())
    }

    #[test]
    fn row52_password_files() {
        let two = vec!["one two ".to_owned(), "caf\u{e9}".to_owned()];
        assert_eq!(list("one two \ncaf\u{e9}\n".as_bytes()), Ok(two.clone()));
        assert_eq!(
            list("\u{feff}one two \r\n\r\n\ncaf\u{e9}".as_bytes()),
            Ok(two.clone())
        );
        let text = "\u{feff}one two \r\ncaf\u{e9}\r\n";
        let little: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let big: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(list(&little), Ok(two.clone()));
        assert_eq!(list(&big), Ok(two));
        assert_eq!(list(b"  \n"), Ok(vec!["  ".to_owned()]));
        for wrong in [&b""[..], b"\n\r\n", b"\xff\xfe", b"a\xffb", &[b'a'; 70_000]] {
            assert!(list(wrong).is_err());
        }
    }

    /// What [`PasswordProvider::password`] gives, asked again and again.
    fn replies(provider: &Provider, entry: Option<&str>, times: u32) -> Vec<String> {
        (1..=times)
            .map(|attempt| {
                let request = PasswordRequest {
                    archive: Path::new("secret.7z"),
                    entry,
                    attempt,
                    previous: None,
                };
                match provider.password(&request) {
                    PasswordReply::Password(password) => password.expose().to_owned(),
                    PasswordReply::GiveUp => "<give up>".to_owned(),
                    PasswordReply::Cancel => "<cancel>".to_owned(),
                }
            })
            .collect()
    }

    fn provider(remembered: &[&str], list: &[&str], ask: Option<Arc<Script>>) -> Provider {
        let passwords = |from: &[&str]| from.iter().map(|&p| Password::new(p)).collect::<Vec<_>>();
        Provider::new(
            Arc::new(Mutex::new(passwords(remembered))),
            Arc::new(passwords(list)),
            ask.map(|ask| ask as Arc<dyn Ask>),
            "secret.7z".to_owned(),
        )
    }

    #[test]
    fn remembered_passwords_come_first_then_the_list_then_three_prompts() {
        let script = Script::new(&[Some("x"), Some("y"), Some("z")]);
        let provider = provider(&["old"], &["old", "file"], Some(script.clone()));
        assert_eq!(
            replies(&provider, None, 6),
            ["old", "file", "x", "y", "z", "<give up>"]
        );
        assert_eq!(
            script.questions(),
            [
                "Password for secret.7z: ",
                "Wrong password. Try again (2 of 3): ",
                "Wrong password. Try again (3 of 3): ",
            ]
        );
        assert!(
            script
                .asked
                .lock()
                .unwrap()
                .iter()
                .all(|(_, secret)| *secret)
        );
        assert!(!provider.declined());
    }

    #[test]
    fn an_empty_answer_gives_up_and_the_end_of_input_cancels() {
        let script = Script::new(&[Some("")]);
        let empty = provider(&[], &[], Some(script));
        assert_eq!(replies(&empty, None, 1), ["<give up>"]);
        assert!(empty.declined());
        let script = Script::new(&[None]);
        assert_eq!(
            replies(&provider(&[], &[], Some(script)), None, 1),
            ["<cancel>"]
        );
        assert_eq!(replies(&provider(&[], &[], None), None, 1), ["<give up>"]);
    }

    #[test]
    fn a_password_that_worked_is_remembered_and_the_next_prompt_names_the_entry() {
        let script = Script::new(&[Some("first"), Some("second")]);
        let provider = provider(&[], &[], Some(script.clone()));
        assert_eq!(replies(&provider, Some("a.txt"), 1), ["first"]);
        provider.accepted(&Password::new("first"));
        assert_eq!(
            *provider.remembered.lock().unwrap(),
            [Password::new("first")]
        );
        // The engine tries what worked by itself; asked again, another is wanted.
        assert_eq!(replies(&provider, Some("docs/b\x1b.txt"), 1), ["second"]);
        assert_eq!(
            script.questions()[1],
            "Password for docs/b\\x1b.txt in secret.7z: "
        );
    }
}
