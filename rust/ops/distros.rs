//! `monitor-distros --paso`: watches alternative distributions (`tools/monitor_distros.py --paso`).
//!
//! Compares each source of `data/distros_alternas.json` (repository head or forum post count) with the
//! previous reading and publishes one `bb-hallazgo/2` per change. It detects activity, it judges nothing.
//! One pass at a time: a lock beside the state covers reading, updating and publishing.

use crate::common::{
    Bounded, Mode, blackbox_data_dir, now_epoch_secs, read_switch_mode, registra_switch,
    run_bounded, to_json_indent1, write_atomic, write_exclusive,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, Instant};

const NAME: &str = "monitor_distros";
const SOURCES_PATH: &str = "data/distros_alternas.json";
const STATE_FILE: &str = "monitor_distros_estado.json";
const FORUM: &str = "https://forums.developer.nvidia.com";
const GIT_TIMEOUT: Duration = Duration::from_secs(30);
const HTTP_TIMEOUT: Duration = Duration::from_secs(22);
/// All readings of a pass; the unit allows 300 s and the result is written after the last one.
const READ_BUDGET: Duration = Duration::from_secs(240);
const GIT_STDOUT_MAX: usize = 64 * 1024;
const HTTP_MAX: usize = 4 << 20;

/// Runs `git ls-remote <url> HEAD` within a time limit: exit code and stdout.
type LsRemote<'a> = dyn Fn(&str, Duration) -> Result<(i32, String), String> + 'a;

pub struct Env<'a> {
    pub ls_remote: &'a LsRemote<'a>,
    pub fetch: &'a dyn Fn(&str, Duration) -> Result<String, String>,
    /// No reading starts after this instant.
    pub deadline: Instant,
    pub tray: &'a Path,
    pub log_dir: &'a Path,
    pub today: &'a str,
    pub node: &'a str,
}

fn not_collected(reason: &str) -> String {
    format!("NOT_COLLECTED: {reason}")
}

/// `<forum>/t/[slug/]<number>`: only the NVIDIA forum is ever fetched.
fn topic_id(url: &str) -> Option<&str> {
    let rest = url.strip_prefix(FORUM)?.strip_prefix("/t/")?;
    let id = match rest.split_once('/') {
        Some((slug, id)) => {
            let ok = !slug.is_empty()
                && slug
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '-');
            ok.then_some(id)?
        }
        None => rest,
    };
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

fn is_sha(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The two marks a reading can produce; the saved state holds nothing else.
fn valid_mark(mark: &str) -> bool {
    is_sha(mark)
        || mark
            .strip_prefix("posts=")
            .is_some_and(|n| n.parse::<u64>().is_ok())
}

/// Current mark of a source: head sha or `posts=N`; `NOT_COLLECTED: ...` otherwise.
pub fn read_mark(source: &Value, env: &Env<'_>) -> String {
    let kind = source["tipo"].as_str().unwrap_or("");
    let url = source["url"].as_str().unwrap_or("");
    let left = env.deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return not_collected("read budget exhausted");
    }
    if kind == "repo" {
        if !url.starts_with("https://") {
            return not_collected("repository URL is not HTTPS");
        }
        return match (env.ls_remote)(url, left.min(GIT_TIMEOUT)) {
            Err(err) => not_collected(&format!("git ls-remote {err}")),
            Ok((code, out)) => {
                let heads: BTreeSet<_> = out
                    .lines()
                    .filter_map(|line| line.strip_suffix("\tHEAD"))
                    .collect();
                if code == 0 && heads.len() == 1 && heads.iter().all(|sha| is_sha(sha)) {
                    heads.into_iter().next().unwrap().to_string()
                } else {
                    not_collected("git ls-remote returned no unique HEAD")
                }
            }
        };
    }
    if kind == "hilo"
        && let Some(id) = topic_id(url)
    {
        let topic = format!("{FORUM}/t/{id}.json");
        return match (env.fetch)(&topic, left.min(HTTP_TIMEOUT)) {
            Err(err) => not_collected(&format!("forum {err}")),
            Ok(body) => serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["posts_count"].as_u64())
                .map(|n| format!("posts={n}"))
                .unwrap_or_else(|| not_collected("forum missing posts_count")),
        };
    }
    not_collected(&format!("type '{kind}' has no comparator"))
}

/// A failed reading counts neither as a change nor as unchanged.
pub fn compare(previous: Option<&str>, current: &str) -> &'static str {
    if current.starts_with("NOT_COLLECTED") {
        return "no_recogido";
    }
    match previous {
        None => "primera_lectura",
        Some(p) if p == current => "sin_cambio",
        Some(_) => "cambio",
    }
}

pub struct Finding<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub confidence: &'a str,
    pub generated: &'a str,
    pub by: &'a str,
    pub node: &'a str,
    pub data: &'a str,
    pub refs: &'a [&'a str],
    pub sources: &'a str,
    pub inference: &'a str,
}

/// The `bb-hallazgo/2` document, byte for byte the layout of `tools/hallazgo.py`.
pub fn build_finding(f: &Finding<'_>) -> String {
    let q = |s: &str| json!(s).to_string();
    let refs: Vec<String> = f.refs.iter().map(|r| q(r)).collect();
    format!(
        "---\nesquema: {}\nid: {}\nprov:generatedAtTime: {}\nprov:wasAttributedTo: {}\nprov:wasGeneratedBy: {}\ntipo: {}\nconfianza: {}\nnodo: {}\ndatos: {}\nrefs: [{}]\n---\n# {}\n\n## Lo que dicen las fuentes\n\n{}\n\n## Conexión nueva (inferencia de este agente)\n\n{}\n",
        q("bb-hallazgo/2"),
        q(f.id),
        q(f.generated),
        q("blackbox"),
        q(f.by),
        q(f.kind),
        q(f.confidence),
        q(f.node),
        q(f.data),
        refs.join(", "),
        f.id,
        f.sources.trim(),
        f.inference.trim(),
    )
}

/// Created exclusively: a published finding is never rewritten. Same id and same text is a no-op.
fn publish(tray: &Path, id: &str, text: &str) -> Result<(), String> {
    let path = tray.join(format!("{id}.md"));
    match write_exclusive(&path, text.as_bytes()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => match fs::read(&path) {
            Ok(existing) if existing == text.as_bytes() => Ok(()),
            _ => Err(format!("{id}.md already exists with other content")),
        },
        Err(err) => Err(format!("{id}.md: {err}")),
    }
}

fn finding_for(source: &Value, previous: &str, current: &str, env: &Env<'_>) -> (String, String) {
    let source_id = source["id"].as_str().unwrap_or("");
    let url = source["url"].as_str().unwrap_or("");
    let id = format!("bb-{}-distros-{source_id}", env.today);
    let data = format!("{source_id}: {previous} -> {current}");
    let sources = format!(
        "- La fuente `{source_id}` ({url}) cambio de `{previous}` a `{current}`; lista en `{SOURCES_PATH}`."
    );
    let text = build_finding(&Finding {
        id: &id,
        kind: "medicion",
        confidence: "medido",
        generated: env.today,
        by: "bb-ops monitor-distros",
        node: env.node,
        data: &data,
        refs: &[],
        sources: &sources,
        inference: "- [inferencia] Hay actividad nueva en la fuente; si trae un mecanismo cosechable para la ATOM lo decide una ficha propia con control negativo.",
    });
    (id, text)
}

pub struct Pass {
    pub event: Value,
    pub errors: Vec<String>,
}

/// The whole list is checked before the first reading. An id names the mark and the finding file.
fn check_sources(sources: &[Value]) -> Result<(), String> {
    if sources.is_empty() {
        return Err("the source list is empty".to_string());
    }
    let mut seen = BTreeSet::new();
    for (index, source) in sources.iter().enumerate() {
        let id = source["id"].as_str().filter(|id| {
            (1..=40).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
        let kind = source["tipo"].as_str().filter(|k| !k.is_empty());
        let url = source["url"].as_str().filter(|u| {
            u.starts_with("https://")
                && !u.contains(|c: char| c.is_whitespace() || c.is_control() || c == '`')
        });
        let (Some(id), Some(_), Some(_)) = (id, kind, url) else {
            return Err(format!("source {index}: invalid id, tipo or url"));
        };
        if !seen.insert(id) {
            return Err(format!("source {index}: duplicated id {id}"));
        }
    }
    Ok(())
}

/// Absent is the first reading. Anything that is not a map of valid marks is an error and stays as it is.
fn load_marks(state: &Path) -> Result<Map<String, Value>, String> {
    let shown = state.display();
    let text = match fs::read_to_string(state) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Map::new()),
        Err(err) => return Err(format!("{shown} not read, left untouched: {err}")),
    };
    let marks: Map<String, Value> = serde_json::from_str(&text)
        .map_err(|err| format!("{shown} is not a JSON object, left untouched: {err}"))?;
    if marks.values().any(|v| !v.as_str().is_some_and(valid_mark)) {
        return Err(format!("{shown} holds an invalid mark, left untouched"));
    }
    Ok(marks)
}

fn lock_pass(state: &Path) -> Result<File, String> {
    let path = state.with_extension("lock");
    let failed = |err: String| format!("lock {}: {err}", path.display());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| failed(e.to_string()))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| failed(e.to_string()))?;
    let deadline = Instant::now() + Duration::from_millis(150);
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(err) => return Err(failed(err.to_string())),
        }
    }
    Ok(file)
}

/// `off` reads nothing. Otherwise saves the marks, publishes one finding per change and records.
pub fn step(
    mode: Mode,
    sources: &[Value],
    state: &Path,
    env: &Env<'_>,
) -> Result<Option<Pass>, String> {
    if mode == Mode::Off {
        return Ok(None);
    }
    check_sources(sources)?;
    let _lock = lock_pass(state)?;
    let mut marks = load_marks(state)?;
    let mut verdicts = Map::new();
    let mut errors = Vec::new();
    for source in sources {
        let id = source["id"].as_str().unwrap_or("");
        let mark = read_mark(source, env);
        let previous = marks.get(id).and_then(Value::as_str);
        let verdict = compare(previous, &mark);
        verdicts.insert(id.to_string(), json!(verdict));
        if verdict == "cambio" {
            let (finding, text) = finding_for(source, previous.unwrap_or(""), &mark, env);
            if let Err(err) = publish(env.tray, &finding, &text) {
                errors.push(err);
                continue; // keep the old mark so the change is reported again
            }
        }
        if verdict != "no_recogido" {
            marks.insert(id.to_string(), json!(mark));
        }
    }
    write_atomic(state, to_json_indent1(&Value::Object(marks)).as_bytes())
        .map_err(|e| format!("write({}): {e}", state.display()))?;
    let changed = verdicts.values().any(|v| v == "cambio");
    let missed: Vec<&String> = verdicts
        .iter()
        .filter(|(_, v)| *v == "no_recogido")
        .map(|(k, _)| k)
        .collect();
    let event = json!({"modo": mode.as_str(), "habria_actuado": changed, "veredictos": verdicts, "no_recogidas": missed});
    registra_switch(NAME, event.clone(), Some(env.log_dir))?;
    Ok(Some(Pass { event, errors }))
}

/// `git` is the program to run; no redirect is followed.
fn git_ls_remote(git: &[&str], url: &str, timeout: Duration) -> Result<(i32, String), String> {
    let mut argv = git.to_vec();
    argv.extend(["-c", "http.followRedirects=false", "ls-remote", "--"]);
    argv.extend([url, "HEAD"]);
    let mut spec = Bounded::new(&argv, timeout, GIT_STDOUT_MAX);
    spec.env = &[
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_ALLOW_PROTOCOL", "https"),
    ];
    let ran = run_bounded(spec).map_err(|e| e.to_string())?;
    Ok((ran.code, ran.stdout))
}

/// `curl` is the program to run. No `--location`, and `--disable` keeps a `.curlrc` from adding it.
fn curl_get(curl: &[&str], url: &str, timeout: Duration) -> Result<String, String> {
    let max = HTTP_MAX.to_string();
    let mut argv = curl.to_vec();
    argv.extend(["--disable", "--silent", "--fail", "--proto", "=https"]);
    argv.extend([
        "--max-time",
        "20",
        "--max-filesize",
        &max,
        "--write-out",
        "\n%{http_code}",
        "--url",
        url,
    ]);
    let ran = run_bounded(Bounded::new(&argv, timeout, HTTP_MAX)).map_err(|e| e.to_string())?;
    if ran.code != 0 {
        return Err(format!("curl rc={}", ran.code));
    }
    let (body, status) = ran.stdout.rsplit_once('\n').ok_or("missing HTTP status")?;
    if status != "200" {
        return Err(format!("HTTP status {status}"));
    }
    Ok(body.to_string())
}

fn local_date() -> String {
    let secs = now_epoch_secs() as libc::time_t;
    // SAFETY: `tm` is plain data and localtime_r fills it from a valid time.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    format!(
        "{:04}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday
    )
}

/// `node-<8 hex of sha256(machine-id)>`, shared with the incident reports.
fn anonymous_node(machine_id: &Path) -> String {
    let Ok(id) = fs::read_to_string(machine_id) else {
        return "COLLECTION_FAILED".to_string();
    };
    let mut spec = Bounded::new(&["sha256sum"], Duration::from_secs(5), 256);
    spec.stdin = Some(id.trim().as_bytes());
    match run_bounded(spec) {
        Ok(ran) if ran.code == 0 && ran.stdout.len() >= 8 => format!("node-{}", &ran.stdout[..8]),
        _ => "COLLECTION_FAILED".to_string(),
    }
}

pub fn run_monitor_distros_paso() -> i32 {
    let mode = read_switch_mode(NAME);
    if mode == Mode::Off {
        println!("null");
        return 0;
    }
    let sources = fs::read_to_string(SOURCES_PATH)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["fuentes"].as_array().cloned());
    let Some(sources) = sources else {
        eprintln!("monitor-distros: {SOURCES_PATH} unreadable (run from the blackbox root)");
        return 2;
    };
    let data = blackbox_data_dir();
    let today = local_date();
    let node = anonymous_node(Path::new("/etc/machine-id"));
    let env = Env {
        ls_remote: &|url, timeout| git_ls_remote(&["git"], url, timeout),
        fetch: &|url, timeout| curl_get(&["curl"], url, timeout),
        deadline: Instant::now() + READ_BUDGET,
        tray: &data.join("hallazgos"),
        log_dir: &data.join("interruptores"),
        today: &today,
        node: &node,
    };
    match step(mode, &sources, &data.join(STATE_FILE), &env) {
        Ok(Some(pass)) => {
            println!("{}", to_json_indent1(&pass.event));
            for err in &pass.errors {
                eprintln!("monitor-distros: {err}");
            }
            i32::from(!pass.errors.is_empty())
        }
        Ok(None) => 0,
        Err(err) => {
            eprintln!("monitor-distros: {err}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::test_dir;
    use std::cell::RefCell;

    const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn repo() -> Value {
        json!({"id": "graham33-nixos", "tipo": "repo", "url": "https://github.com/graham33/nixos-dgx-spark"})
    }

    fn thread() -> Value {
        json!({"id": "foro-1", "tipo": "hilo", "url": format!("{FORUM}/t/alternative-distro/349124")})
    }

    struct Fake {
        dir: std::path::PathBuf,
        head: RefCell<Result<(i32, String), String>>,
        body: RefCell<Result<String, String>>,
        urls: RefCell<Vec<String>>,
        budget: std::cell::Cell<Duration>,
        limits: RefCell<Vec<Duration>>,
    }

    impl Fake {
        fn new(label: &str) -> Self {
            Fake {
                dir: test_dir(label),
                head: RefCell::new(Ok((0, format!("{SHA_A}\tHEAD\n")))),
                body: RefCell::new(Ok(r#"{"posts_count":42}"#.to_string())),
                urls: RefCell::new(Vec::new()),
                budget: std::cell::Cell::new(READ_BUDGET),
                limits: RefCell::new(Vec::new()),
            }
        }

        fn with<T>(&self, body: impl FnOnce(&Env<'_>) -> T) -> T {
            let ls_remote = |url: &str, limit| {
                self.limits.borrow_mut().push(limit);
                self.urls.borrow_mut().push(url.to_string());
                self.head.borrow().clone()
            };
            let fetch = |url: &str, limit| {
                self.limits.borrow_mut().push(limit);
                self.urls.borrow_mut().push(url.to_string());
                self.body.borrow().clone()
            };
            body(&Env {
                ls_remote: &ls_remote,
                fetch: &fetch,
                deadline: Instant::now() + self.budget.get(),
                tray: &self.dir.join("tray"),
                log_dir: &self.dir.join("log"),
                today: "2026-10-13",
                node: "node-00000000",
            })
        }

        fn step(&self, mode: Mode, sources: &[Value]) -> Option<Pass> {
            self.with(|env| step(mode, sources, &self.dir.join("state.json"), env).unwrap())
        }
    }

    #[test]
    fn marks_come_only_from_valid_answers() {
        let fake = Fake::new("distros-mark");
        let mark = |source: &Value| fake.with(|env| read_mark(source, env));
        assert_eq!(mark(&repo()), SHA_A);
        assert_eq!(mark(&thread()), "posts=42");
        assert_eq!(fake.urls.borrow()[1], format!("{FORUM}/t/349124.json"));
        for head in [
            Ok((0, String::new())),
            Ok((128, format!("{SHA_A}\tHEAD\n"))),
            Ok((0, "<html>\tHEAD".to_string())),
            Ok((0, SHA_A.to_string())),
            Ok((0, format!("{SHA_A}\trefs/remotes/origin/HEAD\n"))),
            Ok((0, format!("{SHA_A} HEAD\n"))),
            Ok((0, format!("{SHA_A}\tHEAD\n{SHA_B}\tHEAD\n"))),
            Err("timeout".to_string()),
        ] {
            *fake.head.borrow_mut() = head;
            assert!(mark(&repo()).starts_with("NOT_COLLECTED"));
        }
        for body in [
            Ok("no json".to_string()),
            Ok("{}".to_string()),
            Err("x".to_string()),
        ] {
            *fake.body.borrow_mut() = body;
            assert!(mark(&thread()).starts_with("NOT_COLLECTED"));
        }
        fake.urls.borrow_mut().clear();
        for source in [
            json!({"tipo": "repo", "url": "ext::sh -c id"}),
            json!({"tipo": "repo", "url": "--upload-pack=id"}),
            json!({"tipo": "hilo", "url": "https://other.example/t/1"}),
            json!({"tipo": "hilo", "url": format!("{FORUM}.other.example/t/1")}),
            json!({"tipo": "hilo", "url": format!("{FORUM}/t/a/b/1")}),
            json!({"tipo": "guia", "url": "https://kairos.io/docs/"}),
        ] {
            assert!(mark(&source).starts_with("NOT_COLLECTED"), "{source}");
        }
        assert!(fake.urls.borrow().is_empty());
        let _ = fs::remove_dir_all(&fake.dir);
    }

    #[test]
    fn one_finding_per_change_and_a_failed_reading_keeps_the_mark() {
        let fake = Fake::new("distros-step");
        let guide = json!({"id": "kairos", "tipo": "guia", "url": "https://kairos.io/docs/"});
        let sources = [repo(), guide];
        let tray = fake.dir.join("tray");
        assert!(fake.step(Mode::Off, &sources).is_none());
        assert!(!fake.dir.join("state.json").exists() && fake.urls.borrow().is_empty());

        let first = fake.step(Mode::Observar, &sources).unwrap().event;
        assert_eq!(
            first["veredictos"],
            json!({"graham33-nixos": "primera_lectura", "kairos": "no_recogido"})
        );
        assert_eq!(first["habria_actuado"], false);
        assert_eq!(first["no_recogidas"], json!(["kairos"]));
        let same = fake.step(Mode::Observar, &sources).unwrap().event;
        assert_eq!(same["veredictos"]["graham33-nixos"], "sin_cambio");
        assert!(!tray.exists());

        *fake.head.borrow_mut() = Err("timeout".to_string());
        let lost = fake.step(Mode::Actuar, &sources).unwrap().event;
        assert_eq!(lost["veredictos"]["graham33-nixos"], "no_recogido");
        let state = fs::read_to_string(fake.dir.join("state.json")).unwrap();
        assert!(state.contains(SHA_A), "{state}");

        *fake.head.borrow_mut() = Ok((0, format!("{SHA_B}\tHEAD\n")));
        let changed = fake.step(Mode::Observar, &sources).unwrap();
        assert!(changed.errors.is_empty());
        assert_eq!(changed.event["habria_actuado"], true);
        let path = tray.join("bb-2026-10-13-distros-graham33-nixos.md");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(SHA_A) && text.contains(SHA_B) && text.contains(SOURCES_PATH));
        assert_eq!(fs::read_dir(&tray).unwrap().count(), 1);
        assert_eq!(
            fs::read_to_string(fake.dir.join("log/monitor_distros.jsonl"))
                .unwrap()
                .lines()
                .count(),
            4
        );

        // A second change on the same day collides: it is reported and not forgotten.
        *fake.head.borrow_mut() = Ok((0, format!("{SHA_A}\tHEAD\n")));
        let collided = fake.step(Mode::Observar, &sources).unwrap();
        assert_eq!(collided.errors.len(), 1);
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        let state = fs::read_to_string(fake.dir.join("state.json")).unwrap();
        assert!(state.contains(SHA_B), "{state}");
        let _ = fs::remove_dir_all(&fake.dir);
    }

    #[test]
    fn finding_matches_the_golden_contract_and_the_node_hash() {
        let golden = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/contrato/bb_hallazgo_2.md"),
        )
        .unwrap();
        let built = build_finding(&Finding {
            id: "bb-2026-11-01-corte-abrupto-0123abcd",
            kind: "corte_abrupto",
            confidence: "medido",
            generated: "2026-11-01T09:30:00-06:00",
            by: "bb reboots",
            node: "node-00000000",
            data: "reboots.jsonl#0123abcd0123abcd0123abcd0123abcd",
            refs: &["investigations/cortes/00_INDICE.md"],
            sources: "- Veredicto de `reboots.jsonl`: **CORTE_ABRUPTO** para el boot `0123abcd`.",
            inference: "- [inferencia] La causa queda INDETERMINADA.",
        });
        assert_eq!(built, golden);

        let dir = test_dir("distros-node");
        fs::write(dir.join("machine-id"), "abc\n").unwrap();
        assert_eq!(anonymous_node(&dir.join("machine-id")), "node-ba7816bf");
        assert_eq!(anonymous_node(&dir.join("absent")), "COLLECTION_FAILED");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_whole_list_is_checked_before_the_first_reading() {
        let fake = Fake::new("distros-list");
        let state = fake.dir.join("state.json");
        let with = |key: &str, value: Value| {
            let mut bad = thread();
            bad[key] = value;
            vec![repo(), bad]
        };
        for sources in [
            Vec::new(),
            vec![repo(), repo()],
            vec![repo(), json!("x")],
            with("id", json!("../x")),
            with("id", Value::Null),
            with("tipo", json!("")),
            with("url", json!("http://plain.example")),
            with("url", json!("https://a.example/`x")),
        ] {
            let got = fake.with(|env| step(Mode::Observar, &sources, &state, env));
            assert!(got.is_err(), "{sources:?}");
        }
        assert!(fake.urls.borrow().is_empty() && !state.exists());
        let shipped = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCES_PATH));
        let shipped: Value = serde_json::from_str(&shipped.unwrap()).unwrap();
        check_sources(shipped["fuentes"].as_array().unwrap()).unwrap();
        let _ = fs::remove_dir_all(&fake.dir);
    }

    #[test]
    fn an_unusable_state_is_an_error_and_stays_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let fake = Fake::new("distros-state");
        let state = fake.dir.join("state.json");
        let pass = || fake.with(|env| step(Mode::Observar, &[repo()], &state, env));
        for broken in [
            r#"{"previous":"retained","#,
            "[1]",
            r#"{"graham33-nixos":7}"#,
            r#"{"graham33-nixos":"NOT_COLLECTED: x"}"#,
        ] {
            fs::write(&state, broken).unwrap();
            assert!(pass().is_err(), "{broken}");
            assert_eq!(fs::read_to_string(&state).unwrap(), broken);
        }
        fs::remove_file(&state).unwrap();
        fs::create_dir(&state).unwrap();
        assert!(pass().is_err());
        assert!(fake.urls.borrow().is_empty() && !fake.dir.join("log").exists());
        fs::remove_dir(&state).unwrap();

        pass().unwrap();
        fs::set_permissions(&state, fs::Permissions::from_mode(0o600)).unwrap();
        pass().unwrap();
        let mode = fs::metadata(&state).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = fs::remove_dir_all(&fake.dir);
    }

    #[test]
    fn inherited_lock_is_retried_after_a_short_fork() {
        let fake = Fake::new("distros-inherited-lock");
        let state = fake.dir.join("state.json");
        let held = lock_pass(&state).unwrap();
        // SAFETY: the child calls only async-signal-safe libc functions before exiting.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            unsafe {
                libc::usleep(30_000);
                libc::_exit(0)
            }
        }
        drop(held);
        let next = lock_pass(&state);
        unsafe {
            libc::waitpid(pid, std::ptr::null_mut(), 0);
        }
        assert!(next.is_ok());
        drop(next);
        let _ = fs::remove_dir_all(fake.dir);
    }

    #[test]
    fn one_pass_at_a_time() {
        let fake = Fake::new("distros-lock");
        let state = fake.dir.join("state.json");
        let held = lock_pass(&state).unwrap();
        let got = fake.with(|env| step(Mode::Observar, &[repo()], &state, env));
        assert!(got.is_err_and(|e| e.starts_with("lock ")));
        assert!(fake.urls.borrow().is_empty() && !state.exists());
        drop(held);
        fake.step(Mode::Observar, &[repo()]).unwrap();

        // The lock is still held while the finding is published and the state written.
        let tray = fake.dir.join("tray");
        *fake.head.borrow_mut() = Ok((0, format!("{SHA_B}\tHEAD\n")));
        let ls_remote = |_: &str, _| {
            assert!(
                lock_pass(&state).is_err(),
                "the pass does not hold the lock"
            );
            fake.head.borrow().clone()
        };
        fake.with(|env| {
            let env = Env {
                ls_remote: &ls_remote,
                tray: &tray,
                ..*env
            };
            step(Mode::Observar, &[repo()], &state, &env).unwrap();
        });
        assert_eq!(fs::read_dir(&tray).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&fake.dir);
    }

    #[test]
    fn readings_fit_the_budget_and_the_rest_is_recorded_as_missed() {
        let fake = Fake::new("distros-budget");
        let sources = [repo(), thread()];
        fake.budget.set(Duration::from_secs(5));
        fake.step(Mode::Observar, &sources).unwrap();
        assert_eq!(fake.limits.borrow().len(), 2);
        assert!(fake.limits.borrow().iter().all(|l| l.as_secs() < 5));
        fake.urls.borrow_mut().clear();
        fake.budget.set(Duration::ZERO);
        let late = fake.step(Mode::Observar, &sources).unwrap().event;
        assert_eq!(late["no_recogidas"], json!(["foro-1", "graham33-nixos"]));
        assert!(fake.urls.borrow().is_empty());
        const { assert!(READ_BUDGET.as_secs() < 300) };
        let _ = fs::remove_dir_all(&fake.dir);
    }

    #[test]
    fn forum_requires_http_200() {
        let dir = test_dir("distros-http");
        let script = dir.join("curl.sh");
        for (status, valid) in [(200, true), (302, false), (404, false)] {
            fs::write(
                &script,
                format!("printf '%s\\n%s' '{{\"posts_count\":42}}' '{status}'"),
            )
            .unwrap();
            assert_eq!(
                curl_get(
                    &["sh", script.to_str().unwrap()],
                    "https://example.invalid",
                    Duration::from_secs(2)
                )
                .is_ok(),
                valid
            );
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_real_commands_follow_no_redirect() {
        let dir = test_dir("distros-argv");
        let script = dir.join("fake.sh");
        fs::write(
            &script,
            "printf '%s\\n' \"$GIT_ALLOW_PROTOCOL $GIT_TERMINAL_PROMPT\" \"$@\"; printf '200'\n",
        )
        .unwrap();
        let program = ["sh", script.to_str().unwrap()];
        let limit = Duration::from_secs(10);
        let (code, git) = git_ls_remote(&program, "https://a.example/r", limit).unwrap();
        assert_eq!(code, 0);
        assert_eq!(
            git.lines().take(7).collect::<Vec<_>>(),
            [
                "https 0",
                "-c",
                "http.followRedirects=false",
                "ls-remote",
                "--",
                "https://a.example/r",
                "HEAD"
            ]
        );
        let curl = curl_get(&program, "https://a.example/t.json", limit).unwrap();
        let args: Vec<&str> = curl.lines().skip(1).collect();
        assert_eq!(args[0], "--disable");
        assert!(
            !args
                .iter()
                .any(|a| a.starts_with("--location") || a.starts_with("-L"))
        );
        assert!(!args.contains(&"--proto-redir") && !args.contains(&"--max-redirs"));
        assert_eq!(
            args[args.len() - 2..],
            ["--url", "https://a.example/t.json"]
        );
        let _ = fs::remove_dir_all(dir);
    }
}
