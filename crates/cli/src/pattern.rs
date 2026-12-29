//! The patterns of `-i` and `-e`.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug)]
enum Token {
    Literal(char),
    /// `?`
    One,
    /// `*`
    Star,
    /// `**`
    AnyRun,
    /// `**/`: whole folders, or nothing.
    Folders,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

// Matching runs for every entry of an archive, so what it needs room for is
// kept from one entry to the next.
thread_local! {
    static NAME: RefCell<String> = const { RefCell::new(String::new()) };
    static POSITIONS: RefCell<Positions> = RefCell::default();
}

/// What a pattern with wildcards is matched in.
#[derive(Default)]
struct Positions {
    /// The path, a character at a time.
    text: Vec<char>,
    /// Where in `text` the tokens so far can have reached, and where the next
    /// one can.
    reached: Vec<bool>,
    next: Vec<bool>,
}

/// One compiled pattern.
#[derive(Debug)]
pub struct Pattern {
    /// As typed, for an exact path to match itself.
    exact: String,
    tokens: Vec<Token>,
    /// Whether every token stands for one character, itself.
    literal: bool,
    /// Whether it starts at the top rather than at any folder.
    anchored: bool,
    ignore_case: bool,
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// An entry's path as patterns see it: `/` between names, no `./`, no trailing
/// separator. Windows also reads `\` as a separator.
pub fn normalize(path: &str, windows: bool) -> String {
    let mut normalized = String::new();
    normalize_into(path, windows, &mut normalized);
    normalized
}

fn normalize_into(path: &str, windows: bool, into: &mut String) {
    into.clear();
    for part in path.split(|c| c == '/' || (windows && c == '\\')) {
        if !matches!(part, "" | ".") {
            if !into.is_empty() {
                into.push('/');
            }
            into.push_str(part);
        }
    }
}

impl Pattern {
    pub fn new(typed: &str, ignore_case: bool, windows: bool) -> Self {
        let text = if windows {
            typed.replace('\\', "/")
        } else {
            typed.to_owned()
        };
        let trimmed = text.trim_end_matches('/');
        let anchored = trimmed.contains('/');
        let mut body = trimmed;
        while let Some(rest) = body.strip_prefix('/').or_else(|| body.strip_prefix("./")) {
            body = rest;
        }
        let mut exact = normalize(typed, windows);
        if ignore_case {
            exact = exact.chars().map(fold).collect();
        }
        let tokens = parse(body);
        Self {
            exact,
            literal: tokens.iter().all(|t| matches!(t, Token::Literal(_))),
            tokens,
            anchored,
            ignore_case,
        }
    }

    /// Whether the entry at `path`, already [`normalize`]d, is matched, either
    /// itself or because a folder above it is.
    pub fn matches(&self, path: &str) -> bool {
        // A path copied from a listing matches itself, brackets and all.
        if !self.exact.is_empty() && self.reads(path, self.exact.chars(), |wanted, c| wanted == c) {
            return true;
        }
        if self.tokens.is_empty() {
            return false;
        }
        if !self.literal {
            return POSITIONS.with_borrow_mut(|room| self.matches_wildcards(path, room));
        }
        // With no wildcards there is only comparing, from the top and, unless
        // the pattern is anchored, from each folder.
        let at = |rest| self.reads(rest, &self.tokens, |token, c| self.one(token, c));
        at(path) || !self.anchored && path.match_indices('/').any(|(i, _)| at(&path[i + 1..]))
    }

    fn folded(&self, c: char) -> char {
        if self.ignore_case { fold(c) } else { c }
    }

    /// Whether `path` starts with what is `wanted`, up to the end of a name.
    fn reads<W>(
        &self,
        path: &str,
        wanted: impl IntoIterator<Item = W>,
        same: impl Fn(W, char) -> bool,
    ) -> bool {
        let mut chars = path.chars().map(|c| self.folded(c));
        wanted
            .into_iter()
            .all(|wanted| chars.next().is_some_and(|c| same(wanted, c)))
            && matches!(chars.next(), None | Some('/'))
    }

    fn matches_wildcards(&self, path: &str, room: &mut Positions) -> bool {
        let Positions {
            text,
            reached,
            next,
        } = room;
        text.clear();
        text.extend(path.chars().map(|c| self.folded(c)));

        reached.clear();
        reached.extend((0..=text.len()).map(|i| i == 0 || !self.anchored && text[i - 1] == '/'));
        for token in &self.tokens {
            next.clear();
            next.resize(text.len() + 1, false);
            match token {
                Token::Star | Token::AnyRun => {
                    for i in 0..=text.len() {
                        next[i] |= reached[i];
                        if next[i]
                            && i < text.len()
                            && (matches!(token, Token::AnyRun) || text[i] != '/')
                        {
                            next[i + 1] = true;
                        }
                    }
                }
                Token::Folders => {
                    let mut started = false;
                    for i in 0..=text.len() {
                        next[i] = reached[i] || started && text[i - 1] == '/';
                        started |= reached[i];
                    }
                }
                _ => {
                    for (i, &c) in text.iter().enumerate() {
                        next[i + 1] = reached[i] && self.one(token, c);
                    }
                }
            }
            std::mem::swap(reached, next);
        }
        reached
            .iter()
            .enumerate()
            .any(|(i, &r)| r && (i == text.len() || text[i] == '/'))
    }

    fn one(&self, token: &Token, c: char) -> bool {
        match token {
            Token::Literal(wanted) => *wanted == c || self.ignore_case && fold(*wanted) == c,
            Token::One => c != '/',
            Token::Class { negated, ranges } => {
                let has = |c| ranges.iter().any(|&(low, high)| (low..=high).contains(&c));
                let found = has(c) || self.ignore_case && c.to_uppercase().next().is_some_and(has);
                c != '/' && found != *negated
            }
            _ => false,
        }
    }
}

fn parse(pattern: &str) -> Vec<Token> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                let stars = chars[i..].iter().take_while(|&&c| c == '*').count();
                let starts_a_name = i == 0 || chars[i - 1] == '/';
                i += stars;
                if stars == 1 {
                    tokens.push(Token::Star);
                } else if starts_a_name && chars.get(i) == Some(&'/') {
                    tokens.push(Token::Folders);
                    i += 1;
                } else {
                    tokens.push(Token::AnyRun);
                }
                continue;
            }
            '?' => tokens.push(Token::One),
            '[' => {
                if let Some((class, after)) = class(&chars, i + 1) {
                    tokens.push(class);
                    i = after;
                    continue;
                }
                tokens.push(Token::Literal('['));
            }
            c => tokens.push(Token::Literal(c)),
        }
        i += 1;
    }
    tokens
}

/// The set that starts at `from`, just inside its `[`, and where it ends.
fn class(chars: &[char], from: usize) -> Option<(Token, usize)> {
    let negated = chars.get(from) == Some(&'!');
    let start = from + usize::from(negated);
    // A `]` right at the start is a member.
    let end = start + 1 + chars.get(start + 1..)?.iter().position(|&c| c == ']')?;
    let members = &chars[start..end];
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < members.len() {
        if i + 2 < members.len() && members[i + 1] == '-' {
            ranges.push((members[i], members[i + 2]));
            i += 3;
        } else {
            ranges.push((members[i], members[i]));
            i += 1;
        }
    }
    Some((Token::Class { negated, ranges }, end + 1))
}

/// An `-i` pattern, and what became of it.
struct Include {
    typed: String,
    pattern: Pattern,
    /// The same without regard to case, to suggest what was meant.
    loose: Pattern,
    matched: AtomicBool,
    near: OnceLock<String>,
}

/// The selection that the `-i` and `-e` of a run ask for.
pub struct Matcher {
    include: Vec<Include>,
    exclude: Vec<Pattern>,
    windows: bool,
}

impl Matcher {
    pub fn new(include: &[String], exclude: &[String], ignore_case: bool, windows: bool) -> Self {
        let include = include
            .iter()
            .map(|typed| Include {
                typed: typed.clone(),
                pattern: Pattern::new(typed, ignore_case, windows),
                loose: Pattern::new(typed, true, windows),
                matched: AtomicBool::new(false),
                near: OnceLock::new(),
            })
            .collect();
        Self {
            include,
            exclude: exclude
                .iter()
                .map(|typed| Pattern::new(typed, ignore_case, windows))
                .collect(),
            windows,
        }
    }

    /// Whether the entry at `path` is wanted: it matches any `-i`, or there is
    /// none, and no `-e`.
    pub fn selects(&self, path: &str) -> bool {
        if self.include.is_empty() && self.exclude.is_empty() {
            return true;
        }
        NAME.with_borrow_mut(|name| {
            normalize_into(path, self.windows, name);
            self.selects_normalized(name)
        })
    }

    fn selects_normalized(&self, path: &str) -> bool {
        // Every pattern is tried, to know which of them never match.
        let mut included = self.include.is_empty();
        for include in &self.include {
            if include.pattern.matches(path) {
                include.matched.store(true, Ordering::Relaxed);
                included = true;
            } else if include.near.get().is_none() && include.loose.matches(path) {
                let _ = include.near.set(path.to_owned());
            }
        }
        included && !self.exclude.iter().any(|pattern| pattern.matches(path))
    }

    /// Each `-i` that has matched nothing, with a path that differs from it
    /// only by case, if one was seen.
    pub fn unmatched(&self) -> Vec<(&str, Option<String>)> {
        self.include
            .iter()
            .filter(|include| !include.matched.load(Ordering::Relaxed))
            .map(|include| (include.typed.as_str(), include.near.get().cloned()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, path: &str) -> bool {
        Pattern::new(pattern, false, false).matches(path)
    }

    #[test]
    fn row20_the_pattern_table() {
        for (pattern, path) in [
            ("*.txt", "a.txt"),
            ("*.txt", "docs/a.txt"),
            ("docs/*.txt", "docs/a.txt"),
            ("docs/**", "docs/a/b/c"),
            ("**", "anything/at/all"),
            ("a?c", "abc"),
            ("[abc]", "b"),
            ("[a-z]1", "q1"),
            ("[!a]x", "bx"),
            ("/README.md", "README.md"),
            ("docs", "docs/a.md"),
            ("docs", "src/docs/a.md"),
            ("docs/", "docs"),
            ("src/**/*.rs", "src/main.rs"),
            ("src/**/*.rs", "src/a/b/main.rs"),
            ("**/b", "b"),
            ("a**b", "a/x/b"),
            ("[*]", "*"),
            ("[[]", "["),
            ("[]]", "]"),
            ("a[b", "a[b"),
            ("x/a[1].txt", "x/a[1].txt"),
            ("a[1]", "a[1]/inside"),
        ] {
            assert!(matches(pattern, path), "{pattern} should match {path}");
        }
        for (pattern, path) in [
            ("*.txt", "a.txt.bak"),
            ("docs/*.txt", "docs/sub/a.txt"),
            ("docs/*.txt", "src/docs/a.txt"),
            ("docs/**", "docsx/a"),
            ("a?c", "a/c"),
            ("a*c", "a/c"),
            ("[!a]x", "ax"),
            ("/README.md", "docs/README.md"),
            ("readme.md", "README.md"),
            ("docs", "mydocs/a"),
            ("src/**/*.rs", "other/main.rs"),
            ("", "a"),
        ] {
            assert!(!matches(pattern, path), "{pattern} should not match {path}");
        }
    }

    #[test]
    fn row20_case_and_backslashes_per_platform() {
        assert!(Pattern::new("readme.md", true, false).matches("README.md"));
        assert!(Pattern::new("[a-z].MD", true, false).matches("Q.md"));
        assert!(Pattern::new("docs\\a.txt", false, true).matches("docs/a.txt"));
        assert!(!Pattern::new("docs\\a.txt", false, false).matches("docs/a.txt"));
        assert!(Pattern::new("docs\\a.txt", false, false).matches("docs\\a.txt"));
    }

    #[test]
    fn paths_are_compared_without_dots_and_trailing_separators() {
        assert_eq!(normalize("./a//b/", false), "a/b");
        assert_eq!(normalize(".\\a\\b", true), "a/b");
        assert_eq!(normalize("a\\b", false), "a\\b");
    }

    #[test]
    fn a_hostile_name_does_not_make_matching_slow() {
        let name = "a".repeat(30_000);
        assert!(!matches("*a*a*a*a*a*b", &name));
    }

    /// The matcher as it was when it allocated for every entry and compared
    /// every pattern the same way, to check the present one against.
    fn reference(pattern: &Pattern, path: &str) -> bool {
        let text: Vec<char> = path
            .chars()
            .map(|c| if pattern.ignore_case { fold(c) } else { c })
            .collect();
        let ends_here = |i: usize| i == text.len() || text[i] == '/';

        let exact: Vec<char> = pattern.exact.chars().collect();
        if !exact.is_empty() && text.starts_with(&exact) && ends_here(exact.len()) {
            return true;
        }
        if pattern.tokens.is_empty() {
            return false;
        }

        let mut reached: Vec<bool> = (0..=text.len())
            .map(|i| i == 0 || !pattern.anchored && text[i - 1] == '/')
            .collect();
        for token in &pattern.tokens {
            let mut next = vec![false; text.len() + 1];
            match token {
                Token::Star | Token::AnyRun => {
                    for i in 0..=text.len() {
                        next[i] |= reached[i];
                        if next[i]
                            && i < text.len()
                            && (matches!(token, Token::AnyRun) || text[i] != '/')
                        {
                            next[i + 1] = true;
                        }
                    }
                }
                Token::Folders => {
                    let mut started = false;
                    for i in 0..=text.len() {
                        next[i] = reached[i] || started && text[i - 1] == '/';
                        started |= reached[i];
                    }
                }
                _ => {
                    for (i, &c) in text.iter().enumerate() {
                        next[i + 1] = reached[i] && pattern.one(token, c);
                    }
                }
            }
            reached = next;
        }
        reached.iter().enumerate().any(|(i, &r)| r && ends_here(i))
    }

    fn reference_normalize(path: &str, windows: bool) -> String {
        path.split(|c| c == '/' || (windows && c == '\\'))
            .filter(|part| !matches!(*part, "" | "."))
            .collect::<Vec<_>>()
            .join("/")
    }

    /// A xorshift generator: the same cases on every run.
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }

        fn chance(&mut self, one_in: usize) -> bool {
            self.below(one_in) == 0
        }

        fn string(&mut self, pieces: &[&str], most: usize) -> String {
            (0..self.below(most + 1))
                .map(|_| pieces[self.below(pieces.len())])
                .collect()
        }
    }

    /// Few letters, so that they collide, and some whose case folds oddly.
    const NAMES: &[&str] = &[
        "a", "a", "a", "b", "b", "A", "B", "/", "/", "/", ".", "\\", "[", "]", "!", "-", "é", "É",
        "İ", "i", "ß", "ẞ", "k", "K", "\u{212a}", "Σ", "σ", "ς",
    ];
    const WILDCARDS: &[&str] = &["*", "**", "**/", "?", "[ab]", "[!a]", "[a-c]", "[É-é]"];

    fn pattern(random: &mut Random) -> String {
        let wildcards = random.chance(2);
        (0..random.below(9))
            .map(|_| {
                let pieces = if wildcards && random.chance(3) {
                    WILDCARDS
                } else {
                    NAMES
                };
                pieces[random.below(pieces.len())]
            })
            .collect()
    }

    /// Mostly a path made to fit `pattern`, then perhaps spoilt.
    fn path(random: &mut Random, pattern: &str) -> String {
        if random.chance(4) {
            return random.string(NAMES, 10);
        }
        let mut path = String::new();
        for c in pattern.chars() {
            match c {
                '*' => path.push_str(&random.string(NAMES, 2)),
                '?' => path.push_str(NAMES[random.below(NAMES.len())]),
                '[' | ']' if random.chance(2) => path.push('a'),
                c if random.chance(12) => path.extend(c.to_uppercase()),
                c if random.chance(12) => path.extend(c.to_lowercase()),
                c => path.push(c),
            }
        }
        if random.chance(3) {
            path = format!("{}/{path}", random.string(NAMES, 3));
        }
        if random.chance(3) {
            path = format!("{path}/{}", random.string(NAMES, 3));
        }
        if random.chance(8) {
            path.push_str(&random.string(NAMES, 2));
        }
        path
    }

    #[test]
    fn matching_agrees_with_the_reference() {
        const SELECTIONS: usize = 10_000;
        let random = &mut Random(0x9e37_79b9_7f4a_7c15);
        // How often each answer was given, without and with wildcards.
        let mut seen = [[0_u32; 2]; 2];
        for _ in 0..SELECTIONS {
            let (ignore_case, windows) = (random.chance(2), random.chance(2));
            let include: Vec<String> = (0..random.below(3)).map(|_| pattern(random)).collect();
            let exclude: Vec<String> = (0..random.below(2)).map(|_| pattern(random)).collect();
            let matcher = Matcher::new(&include, &exclude, ignore_case, windows);
            let mut matched = vec![false; include.len()];
            let mut near = vec![None; include.len()];

            for _ in 0..8 {
                let typed = include.iter().chain(&exclude).nth(random.below(3));
                let path = path(random, typed.map_or("", String::as_str));
                let normalized = reference_normalize(&path, windows);
                assert_eq!(normalize(&path, windows), normalized, "{path:?}");

                let all = matcher.include.iter().flat_map(|i| [&i.pattern, &i.loose]);
                for pattern in all.chain(&matcher.exclude) {
                    for path in [&path, &normalized] {
                        let expected = reference(pattern, path);
                        assert_eq!(pattern.matches(path), expected, "{pattern:?} {path:?}");
                        seen[usize::from(!pattern.literal)][usize::from(expected)] += 1;
                    }
                }

                let mut included = include.is_empty();
                for (i, include) in matcher.include.iter().enumerate() {
                    if reference(&include.pattern, &normalized) {
                        matched[i] = true;
                        included = true;
                    } else if near[i].is_none() && reference(&include.loose, &normalized) {
                        near[i] = Some(normalized.clone());
                    }
                }
                let excluded = matcher.exclude.iter().any(|p| reference(p, &normalized));
                let wanted = include.is_empty() && exclude.is_empty() || included && !excluded;
                assert_eq!(
                    matcher.selects(&path),
                    wanted,
                    "{include:?} {exclude:?} {path:?}"
                );
            }

            let unmatched: Vec<_> = include
                .iter()
                .zip(matched.iter().zip(near))
                .filter(|(_, (matched, _))| !**matched)
                .map(|(typed, (_, near))| (typed.as_str(), near))
                .collect();
            assert_eq!(matcher.unmatched(), unmatched);
        }
        // Both answers have to be common for the comparison to mean much.
        assert!(seen.as_flattened().iter().all(|&n| n > 5_000), "{seen:?}");
    }
}
