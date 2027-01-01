//! `data/procesos_protegidos.json` for the guards that stop units or signal processes.
//!
//! `bb-watch gpuoom` keeps its own, wider list; this one matches the Python guards exactly.

use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

pub const DEFAULT_PATH: &str = "data/procesos_protegidos.json";

const BB_UNIT: &str = "bb-(?!lab-|portero-suite-)";

/// `(comm, is_prefix, unit fragment or None = the comm itself)`; a test keeps it equal to the file.
const FALLBACK_COMM: &[(&str, bool, Option<&str>)] = &[
    ("claude", true, None),
    ("node", false, None),
    ("cowork-linux-he", false, None),
    ("electron", false, None),
    ("chrome_crashpad", false, None),
    ("Xorg", false, None),
    ("Xwayland", false, None),
    ("gnome-shell", true, None),
    ("gnome-session", true, None),
    ("gdm", true, None),
    ("systemd", true, None),
    ("init", false, None),
    ("sshd", true, None),
    ("tailscaled", false, None),
    ("NetworkManager", false, None),
    ("rustdesk", true, None),
    ("dbus", true, None),
    ("pipewire", true, None),
    ("wireplumber", false, None),
    ("xdg-", true, None),
    ("earlyoom", false, None),
    ("docker", true, None),
    ("containerd", true, None),
    ("vllm", true, None),
    ("VLLM", true, None),
    ("bb", false, Some(BB_UNIT)),
    ("bb-", true, Some(BB_UNIT)),
];
const FALLBACK_UNITS: &[&str] = &["anthropic", "gnome", "session", "user@"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    Char(char),
    One,
    Run,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

impl Token {
    fn takes(&self, c: char) -> bool {
        match self {
            Token::Char(want) => *want == c,
            Token::One | Token::Run => true,
            Token::Class { negated, ranges } => {
                ranges.iter().any(|(a, b)| (*a..=*b).contains(&c)) != *negated
            }
        }
    }
}

/// The `[...]` that starts `text`, with its length; `None` if it never closes.
fn class(text: &[char], negation: char) -> Option<(Token, usize)> {
    let negated = text.get(1) == Some(&negation);
    let first = 1 + usize::from(negated);
    // A `]` in first position is a member, not the end.
    let end = (first + 1..text.len()).find(|&i| text[i] == ']')?;
    let body = &text[first..end];
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < body.len() {
        if i + 2 < body.len() && body[i + 1] == '-' {
            ranges.push((body[i], body[i + 2]));
            i += 3;
        } else {
            ranges.push((body[i], body[i]));
            i += 1;
        }
    }
    Some((Token::Class { negated, ranges }, end + 1))
}

fn regex_class(text: &[char]) -> Option<(Token, usize)> {
    let negated = text.get(1) == Some(&'^');
    let mut at = 1 + usize::from(negated);
    let mut body = Vec::new();
    while at < text.len() {
        if text[at] == ']' && !body.is_empty() {
            break;
        }
        if text[at] == '\\' {
            let next = *text
                .get(at + 1)?
                .is_ascii_punctuation()
                .then(|| &text[at + 1])?;
            body.push((next, true));
            at += 2;
        } else {
            if text[at] == '[' {
                return None;
            }
            body.push((text[at], false));
            at += 1;
        }
    }
    if at == text.len() || body.is_empty() {
        return None;
    }
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < body.len() {
        if i + 2 < body.len() && body[i + 1] == ('-', false) {
            if body[i].0 > body[i + 2].0 {
                return None;
            }
            ranges.push((body[i].0, body[i + 2].0));
            i += 3;
        } else {
            ranges.push((body[i].0, body[i].0));
            i += 1;
        }
    }
    Some((Token::Class { negated, ranges }, at + 1))
}

fn alternatives(text: &str) -> Option<Vec<Vec<Token>>> {
    let mut start = 0;
    let mut escaped = false;
    let mut in_class = false;
    let mut out = Vec::new();
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '[' => in_class = true,
            ']' => in_class = false,
            '|' if !in_class => {
                out.push(fixed(&text[start..i])?);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(fixed(&text[start..])?);
    Some(out)
}

fn literal_prefix(raw: &str) -> String {
    let mut chars = raw.chars();
    let mut prefix = String::new();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(next) if next.is_ascii_punctuation() => prefix.push(next),
                _ => break,
            }
        } else if ".^$|?*+(){}[]".contains(c) {
            break;
        } else {
            prefix.push(c);
        }
    }
    prefix.to_lowercase()
}

/// `fnmatch.fnmatchcase`: `*`, `?` and `[...]`; an unclosed `[` is literal. Every text is a pattern.
pub fn glob(pattern: &str, name: &str) -> bool {
    let text: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let (token, used) = match text[at] {
            '*' => (Token::Run, 1),
            '?' => (Token::One, 1),
            '[' => class(&text[at..], '!').unwrap_or((Token::Char('['), 1)),
            c => (Token::Char(c), 1),
        };
        tokens.push(token);
        at += used;
    }
    let name: Vec<char> = name.chars().collect();
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < name.len() {
        if i < tokens.len() && tokens[i] == Token::Run {
            star = Some(i);
            mark = j;
            i += 1;
        } else if i < tokens.len() && tokens[i].takes(name[j]) {
            i += 1;
            j += 1;
        } else if let Some(s) = star {
            i = s + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    tokens[i..].iter().all(|t| *t == Token::Run)
}

fn literal(text: &str) -> Vec<Token> {
    text.chars().map(Token::Char).collect()
}

/// The fixed-width subset of regex: literals, escaped punctuation, `.` and `[...]`.
fn fixed(raw: &str) -> Option<Vec<Token>> {
    let text: Vec<char> = raw.chars().collect();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let (token, used) = match text[at] {
            '\\' => {
                let next = *text.get(at + 1).filter(|c| c.is_ascii_punctuation())?;
                (Token::Char(next), 2)
            }
            '.' => (Token::One, 1),
            '[' => {
                let (token, used) = regex_class(&text[at..])?;
                (token, used)
            }
            c if "^$|?*+(){}]".contains(c) => return None,
            c => (Token::Char(c), 1),
        };
        tokens.push(token);
        at += used;
    }
    (!tokens.is_empty()).then_some(tokens)
}

fn starts(tokens: &[Token], text: &[char]) -> bool {
    text.len() >= tokens.len() && tokens.iter().zip(text).all(|(t, c)| t.takes(*c))
}

/// An unanchored match of `head` that none of `excluded` follows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UnitPattern {
    head: Vec<Token>,
    excluded: Vec<Vec<Token>>,
}

impl UnitPattern {
    /// A fixed-width pattern, optionally ending in `(?!a|b)`. Anything else is an error.
    fn parse(raw: &str) -> Result<Self, String> {
        let lower = raw.to_lowercase();
        let (head, excluded) = match lower.split_once("(?!") {
            Some((head, tail)) => {
                let list = tail.strip_suffix(')').map(alternatives);
                (head, list.flatten())
            }
            None => (lower.as_str(), Some(Vec::new())),
        };
        match (fixed(head), excluded) {
            (Some(head), Some(excluded)) => Ok(Self { head, excluded }),
            _ => Err(format!("unsupported unit pattern {raw:?}")),
        }
    }

    fn contains(name: &str) -> Self {
        Self {
            head: literal(&name.to_lowercase()),
            excluded: Vec::new(),
        }
    }

    fn matches(&self, name: &[char]) -> bool {
        (0..name.len()).any(|i| {
            starts(&self.head, &name[i..])
                && !self
                    .excluded
                    .iter()
                    .any(|e| starts(e, &name[i + self.head.len()..]))
        })
    }
}

#[derive(Debug, Clone)]
pub struct Protected {
    exact: HashSet<String>,
    prefixes: Vec<String>,
    units: Vec<UnitPattern>,
    /// `None` means the file was used as written.
    pub error: Option<String>,
    origin: String,
    unsafe_prefixes: Vec<String>,
}

impl Protected {
    fn empty(origin: String) -> Self {
        Self {
            exact: HashSet::new(),
            prefixes: Vec::new(),
            units: Vec::new(),
            error: None,
            origin,
            unsafe_prefixes: Vec::new(),
        }
    }

    fn add_comm(&mut self, name: &str, prefix: bool) {
        if prefix {
            self.prefixes.push(name.to_string());
        } else {
            self.exact.insert(name.to_string());
        }
    }

    fn add_unit(&mut self, pattern: &str) -> Option<String> {
        match UnitPattern::parse(pattern) {
            Ok(unit) => {
                self.units.push(unit);
                None
            }
            Err(err) => {
                self.unsafe_prefixes.push(literal_prefix(pattern));
                Some(err)
            }
        }
    }

    fn add_fallback(&mut self) {
        for &(name, prefix, unit) in FALLBACK_COMM {
            self.add_comm(name, prefix);
            match unit {
                Some(pattern) => {
                    self.add_unit(pattern);
                }
                None => self.units.push(UnitPattern::contains(name)),
            }
        }
        for pattern in FALLBACK_UNITS {
            self.add_unit(pattern);
        }
    }

    /// Takes every entry it understands and returns what it did not. A bad entry or a bad
    /// `unidades` section never drops the others.
    fn add_file(&mut self, text: &str) -> Vec<String> {
        let data: Value = match serde_json::from_str(text) {
            Ok(data) => data,
            Err(err) => return vec![err.to_string()],
        };
        let mut problems = Vec::new();
        match data["comm"].as_array().filter(|list| !list.is_empty()) {
            None => problems.push("missing or empty 'comm' array".to_string()),
            Some(list) => {
                for entry in list {
                    let name = entry["nombre"].as_str().filter(|s| !s.is_empty());
                    let (Some(name), Some(prefix)) = (name, entry["prefijo"].as_bool()) else {
                        problems.push("invalid 'comm' entry".to_string());
                        continue;
                    };
                    self.add_comm(name, prefix);
                    match &entry["unidad"] {
                        Value::Null => self.units.push(UnitPattern::contains(name)),
                        Value::String(s) if !s.is_empty() => problems.extend(self.add_unit(s)),
                        _ => problems.push("invalid 'unidad' entry".to_string()),
                    }
                }
            }
        }
        match data["unidades"].as_array() {
            None => problems.push("missing 'unidades' array".to_string()),
            Some(list) => {
                for entry in list {
                    match entry["patron"].as_str().filter(|s| !s.is_empty()) {
                        Some(pattern) => problems.extend(self.add_unit(pattern)),
                        None => problems.push("invalid 'unidades' entry".to_string()),
                    }
                }
            }
        }
        problems
    }

    /// Never fails. Whatever cannot be read or understood adds the embedded fallback on top of what
    /// the file did declare, so the doubt only ever protects more.
    pub fn load(path: &Path) -> Self {
        let mut list = Self::empty(path.display().to_string());
        let problems = match crate::host::read_user_file(path) {
            Ok(text) => list.add_file(&text),
            Err(err) => vec![err.to_string()],
        };
        if !problems.is_empty() {
            list.add_fallback();
            list.error = Some(problems.join("; "));
        }
        list
    }

    pub fn comm(&self, comm: &str) -> bool {
        self.unsafe_prefixes.iter().any(String::is_empty)
            || self.exact.contains(comm)
            || self.prefixes.iter().any(|p| comm.starts_with(p.as_str()))
    }

    pub fn unit(&self, name: &str) -> bool {
        let lower: Vec<char> = name.to_lowercase().chars().collect();
        self.unsafe_prefixes
            .iter()
            .any(|p| name.to_lowercase().starts_with(p))
            || self.units.iter().any(|u| u.matches(&lower))
    }

    /// One line for the journal: which list is in use.
    pub fn describe(&self) -> String {
        let source = match &self.error {
            Some(err) => format!("{} plus the embedded fallback ({err})", self.origin),
            None => self.origin.clone(),
        };
        format!(
            "protected processes: {} exact comm and {} prefixes, from {source}",
            self.exact.len(),
            self.prefixes.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::testing;
    use std::fs;

    const FILE: &str = include_str!("../../data/procesos_protegidos.json");

    #[test]
    fn unsupported_prefixes_fail_closed_and_escaped_punctuation_is_understood() {
        let mut list = Protected::empty("test".into());
        assert!(list.add_unit("bb-lab-critical[0-9]+").is_some());
        assert!(list.unit("bb-lab-critical42.scope"));
        assert!(!list.unit("unrelated.scope"));
        assert!(
            UnitPattern::parse(r"prefix[\-4]")
                .unwrap()
                .matches(&"prefix-".chars().collect::<Vec<_>>())
        );
        let p = UnitPattern::parse(r"prefix(?!a\|b|c)").unwrap();
        assert!(!p.matches(&"prefixa|b".chars().collect::<Vec<_>>()));
        assert!(p.matches(&"prefixother".chars().collect::<Vec<_>>()));
        assert!(list.add_unit("reverse[z-a]").is_some());
        assert!(list.unit("reversewhatever"));
        assert!(list.add_unit("^anything").is_some());
        assert!(list.unit("any.scope") && list.comm("anything"));
    }

    #[test]
    fn real_file_parses_and_equals_the_fallback() {
        let mut from_file = Protected::empty(String::new());
        assert_eq!(from_file.add_file(FILE), Vec::<String>::new());
        let mut fallback = Protected::empty(String::new());
        fallback.add_fallback();
        assert_eq!(from_file.exact, fallback.exact);
        assert_eq!(from_file.prefixes, fallback.prefixes);
        assert_eq!(from_file.units, fallback.units);
    }

    #[test]
    fn unit_and_comm_matching_follow_the_python_rules() {
        let mut list = Protected::empty(String::new());
        list.add_fallback();
        for unit in [
            "bb-usable.service",
            "app-com.anthropic.Claude-1.scope",
            "docker-abc.scope",
            "bb-lab-vllm-motor.scope",
            "org.GNOME.Shell.service",
            "session-2.scope",
        ] {
            assert!(list.unit(unit), "{unit}");
        }
        for unit in [
            "bb-lab-x.scope",
            "bb-portero-suite-7.scope",
            "app-firefox.scope",
        ] {
            assert!(!list.unit(unit), "{unit}");
        }
        assert!(list.comm("claude-desktop") && list.comm("bb") && list.comm("VLLM::EngineCor"));
        assert!(!list.comm("python3") && !list.comm("bbx") && !list.comm("Node"));
    }

    #[test]
    fn broken_or_unsupported_lists_only_ever_protect_more() {
        let (dir, _) = testing::host("protected");
        let path = dir.join("p.json");
        for bad in [
            None,
            Some("{broken"),
            Some("[]"),
            Some(r#"{"comm":[],"unidades":[]}"#),
            Some(r#"{"comm":[{"nombre":"x","prefijo":"yes"}],"unidades":[]}"#),
        ] {
            match bad {
                Some(text) => testing::write(&path, text),
                None => {
                    let _ = fs::remove_file(&path);
                }
            }
            let list = Protected::load(&path);
            assert!(list.error.is_some(), "{bad:?}");
            assert!(list.comm("claude") && list.unit("bb-usable.service"));
            assert!(list.describe().contains("fallback"), "{bad:?}");
        }
        testing::write(
            &path,
            r#"{"comm":[{"nombre":"mine","prefijo":false,"unidad":"a.*b"}],"unidades":[{"patron":"keepme"}]}"#,
        );
        let list = Protected::load(&path);
        assert!(list.error.is_some());
        assert!(list.comm("mine") && list.comm("claude"));
        assert!(list.unit("keepme.scope") && list.unit("gnome.service"));

        testing::write(
            &path,
            r#"{"comm":[{"nombre":"only","prefijo":false}],"unidades":[]}"#,
        );
        let list = Protected::load(&path);
        assert_eq!(list.error, None);
        assert!(list.comm("only") && !list.comm("claude"));
    }

    #[test]
    fn classes_are_honoured_like_the_legacy_readers() {
        let (dir, _) = testing::host("classes");
        let path = dir.join("p.json");
        testing::write(
            &path,
            r#"{"comm":[{"nombre":"only","prefijo":false}],
                "unidades":[{"patron":"critical[0-9]"},{"patron":"org\\.x[^y]z"}]}"#,
        );
        let list = Protected::load(&path);
        assert_eq!(list.error, None);
        assert!(list.unit("bb-lab-critical7.scope") && list.unit("org.xaz.service"));
        assert!(!list.unit("bb-lab-criticalx.scope") && !list.unit("org.xyz.service"));
        for (pattern, name, expected) in [
            ("bb-lab-[0-9]*.scope", "bb-lab-7a.scope", true),
            ("bb-lab-[0-9]*.scope", "bb-lab-a7.scope", false),
            ("job-[!ab].scope", "job-c.scope", true),
            ("job-[!ab].scope", "job-a.scope", false),
            ("x[]]y", "x]y", true),
            ("x[-a]", "x-", true),
            ("x[", "x[", true),
            ("x[z-a]", "xm", false),
            ("*[?]", "why?", true),
        ] {
            assert_eq!(glob(pattern, name), expected, "{pattern} {name}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn comm_rules_survive_a_broken_unit_section_or_entry() {
        let (dir, _) = testing::host("sections");
        let path = dir.join("p.json");
        for units in [
            r#""x""#,
            r#"[{"patron":7}]"#,
            r#"[{"patron":"a+"},{"patron":"keepme"}]"#,
        ] {
            testing::write(
                &path,
                &format!(
                    r#"{{"comm":[{{"nombre":"mine","prefijo":false}},{{"nombre":"bad"}}],"unidades":{units}}}"#
                ),
            );
            let list = Protected::load(&path);
            assert!(list.error.is_some(), "{units}");
            assert!(list.comm("mine") && list.comm("claude"), "{units}");
            assert_eq!(
                list.unit("keepme.scope"),
                units.contains("keepme"),
                "{units}"
            );
        }
        let _ = fs::remove_dir_all(dir);
    }
}
