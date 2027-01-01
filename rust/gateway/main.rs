//! AI TOP ATOM inference gateway launcher and loopback canary probe.
//!
//! Subcommands:
//!   bb-gateway [serve] [--config PATH] [--dry-run]
//!   bb-gateway canario [--url http://127.0.0.1:8000] [--model llmlocal] [--json]

use serde_json::{Map, Number, Value, json};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

const DEFAULT_CONFIG_PATH: &str = "/srv/ai/gateway/active_engine.json";
const CONTAINER_NAME: &str = "llmlocal";
const CONTAINER_CGROUP_PARENT: &str = "bbllmlocal.slice";
const DOCKER_BIN: &str = "/usr/bin/docker";
const DEFAULT_MODEL_MOUNT: &str = "/srv/ai/models:/models";
const NETWORK_MODES: [&str; 2] = ["host", "bridge_loopback"];

const DEFAULT_CANARIO_URL: &str = "http://127.0.0.1:8000";
const DEFAULT_CANARIO_MODEL: &str = "llmlocal";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_HTTP_RESPONSE_BYTES: usize = 1024 * 1024;

const STATUS_OK: &str = "OK";
const STATUS_FAIL: &str = "FALLA";
const STATUS_NOT_COLLECTED: &str = "NOT_COLLECTED";

const REQUIRED_VLLM_FIELDS: [&str; 8] = [
    "image",
    "model_path",
    "served_model_name",
    "host",
    "port",
    "gpu_memory_utilization",
    "max_model_len",
    "container_memory_gb",
];

enum CliCommand {
    Help,
    Serve {
        config_path: String,
        dry_run: bool,
    },
    Canario {
        url: String,
        model: String,
        json_out: bool,
    },
}

fn usage() -> &'static str {
    "Usage:\n  \
     bb-gateway [serve] [--config PATH] [--dry-run]\n  \
     bb-gateway canario [--url http://127.0.0.1:8000] [--model llmlocal] [--json]\n"
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<CliCommand, String> {
    let items: Vec<String> = args.into_iter().collect();
    if items.is_empty() {
        return Ok(CliCommand::Serve {
            config_path: DEFAULT_CONFIG_PATH.to_string(),
            dry_run: false,
        });
    }

    match items[0].as_str() {
        "-h" | "--help" => Ok(CliCommand::Help),
        "canario" => parse_canario_args(&items[1..]),
        "serve" => parse_serve_args(&items[1..]),
        first if first.starts_with('-') => parse_serve_args(&items),
        other => Err(format!("unknown subcommand or argument: {other:?}")),
    }
}

fn parse_serve_args(args: &[String]) -> Result<CliCommand, String> {
    let mut config_path = DEFAULT_CONFIG_PATH.to_string();
    let mut dry_run = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--dry-run" {
            dry_run = true;
            i += 1;
        } else if arg == "--config" {
            let val = args
                .get(i + 1)
                .ok_or_else(|| "missing value for --config".to_string())?;
            config_path = val.clone();
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--config=") {
            if val.is_empty() {
                return Err("empty value for --config".to_string());
            }
            config_path = val.to_string();
            i += 1;
        } else if arg == "-h" || arg == "--help" {
            return Ok(CliCommand::Help);
        } else {
            return Err(format!("unknown serve flag: {arg:?}"));
        }
    }
    Ok(CliCommand::Serve {
        config_path,
        dry_run,
    })
}

fn parse_canario_args(args: &[String]) -> Result<CliCommand, String> {
    let mut url = DEFAULT_CANARIO_URL.to_string();
    let mut model = DEFAULT_CANARIO_MODEL.to_string();
    let mut json_out = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--json" {
            json_out = true;
            i += 1;
        } else if arg == "--url" {
            let val = args
                .get(i + 1)
                .ok_or_else(|| "missing value for --url".to_string())?;
            url = val.clone();
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--url=") {
            if val.is_empty() {
                return Err("empty value for --url".to_string());
            }
            url = val.to_string();
            i += 1;
        } else if arg == "--model" {
            let val = args
                .get(i + 1)
                .ok_or_else(|| "missing value for --model".to_string())?;
            model = val.clone();
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--model=") {
            if val.is_empty() {
                return Err("empty value for --model".to_string());
            }
            model = val.to_string();
            i += 1;
        } else if arg == "-h" || arg == "--help" {
            return Ok(CliCommand::Help);
        } else {
            return Err(format!("unknown canario flag: {arg:?}"));
        }
    }
    Ok(CliCommand::Canario {
        url,
        model,
        json_out,
    })
}

fn required_non_empty_str<'a>(cfg: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    match cfg.get(key) {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s.as_str()),
        _ => Err(format!("active_engine.json: field '{key}' must be a non-empty string")),
    }
}

fn required_port(cfg: &Map<String, Value>) -> Result<u16, String> {
    let raw = cfg
        .get("port")
        .and_then(Value::as_u64)
        .ok_or_else(|| "active_engine.json: field 'port' must be an integer in 1..=65535".to_string())?;
    u16::try_from(raw)
        .ok()
        .filter(|&p| p >= 1)
        .ok_or_else(|| format!("active_engine.json: invalid 'port' {raw}"))
}

fn required_positive_int(cfg: &Map<String, Value>, key: &str) -> Result<u64, String> {
    cfg.get(key)
        .and_then(Value::as_u64)
        .filter(|&v| v > 0)
        .ok_or_else(|| format!("active_engine.json: field '{key}' must be a positive integer"))
}

fn required_positive_number<'a>(cfg: &'a Map<String, Value>, key: &str) -> Result<&'a Number, String> {
    let num = cfg
        .get(key)
        .and_then(Value::as_number)
        .ok_or_else(|| format!("active_engine.json: field '{key}' must be a positive number"))?;
    let val = num.as_f64().unwrap_or(f64::NAN);
    if !val.is_finite() || val <= 0.0 {
        return Err(format!("active_engine.json: field '{key}' invalid: {num}"));
    }
    Ok(num)
}

fn build_env_args(cfg: &Map<String, Value>) -> Result<Vec<String>, String> {
    let mut env_map = BTreeMap::new();
    env_map.insert("NVIDIA_VISIBLE_DEVICES".to_string(), "all".to_string());

    if let Some(extra) = cfg.get("env") {
        let obj = extra
            .as_object()
            .ok_or_else(|| "active_engine.json: 'env' must be a string-to-string object".to_string())?;
        for (k, v) in obj {
            let val = v.as_str().ok_or_else(|| {
                format!("active_engine.json: 'env' only accepts string values; invalid key '{k}'")
            })?;
            env_map.insert(k.clone(), val.to_string());
        }
    }

    let mut args = Vec::with_capacity(env_map.len() * 2);
    for (k, v) in env_map {
        args.push("-e".to_string());
        args.push(format!("{k}={v}"));
    }
    Ok(args)
}

fn build_network_args(cfg: &Map<String, Value>, host: &str, port: u16) -> Result<Vec<String>, String> {
    let mode = match cfg.get("network") {
        None => "host",
        Some(Value::String(s)) => s.as_str(),
        Some(other) => {
            return Err(format!(
                "active_engine.json: 'network' must be a string, got {other} — allowed: {NETWORK_MODES:?}"
            ));
        }
    };

    if !NETWORK_MODES.contains(&mode) {
        return Err(format!(
            "active_engine.json: unknown 'network' {mode:?} — allowed: {NETWORK_MODES:?}"
        ));
    }

    if mode == "host" {
        return Ok(vec!["--network".to_string(), "host".to_string()]);
    }

    // bridge_loopback forwards to the container bridge IP, so binding 127.0.0.1 inside leaves it unreachable.
    if host != "0.0.0.0" {
        return Err(format!(
            "active_engine.json: network='bridge_loopback' requires 'host': '0.0.0.0' (got {host:?}); \
             publishing -p 127.0.0.1:{port}:{port} forwards to the container bridge IP, keeping host exposure loopback-only"
        ));
    }

    Ok(vec!["-p".to_string(), format!("127.0.0.1:{port}:{port}")])
}

fn build_volume_args(cfg: &Map<String, Value>) -> Result<Vec<String>, String> {
    let mut args = vec!["-v".to_string(), DEFAULT_MODEL_MOUNT.to_string()];
    if let Some(extra) = cfg.get("extra_volumes") {
        let list = extra.as_array().ok_or_else(|| {
            "active_engine.json: 'extra_volumes' must be a list of 'src:dst[:mode]' strings".to_string()
        })?;
        for item in list {
            let s = item.as_str().ok_or_else(|| {
                "active_engine.json: 'extra_volumes' must be a list of 'src:dst[:mode]' strings".to_string()
            })?;
            if s.trim().is_empty() || !s.contains(':') {
                return Err(
                    "active_engine.json: 'extra_volumes' must be a list of 'src:dst[:mode]' strings".to_string(),
                );
            }
            args.push("-v".to_string());
            args.push(s.to_string());
        }
    }
    Ok(args)
}

fn build_extra_args(cfg: &Map<String, Value>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    if let Some(extra) = cfg.get("extra_args") {
        let list = extra
            .as_array()
            .ok_or_else(|| "active_engine.json: 'extra_args' must be a list of strings".to_string())?;
        for item in list {
            let s = item
                .as_str()
                .ok_or_else(|| "active_engine.json: 'extra_args' must only contain strings".to_string())?;
            out.push(s.to_string());
        }
    }
    Ok(out)
}

fn build_docker_argv(cfg_val: &Value) -> Result<Vec<String>, String> {
    let cfg = cfg_val
        .as_object()
        .ok_or_else(|| "active_engine.json: top-level value must be a JSON object".to_string())?;

    let engine = match cfg.get("engine").and_then(Value::as_str) {
        Some("vllm") => "vllm",
        other => {
            return Err(format!(
                "unknown or unimplemented engine {other:?} — supported: [\"vllm\"]"
            ));
        }
    };
    let _ = engine;

    let missing: Vec<&str> = REQUIRED_VLLM_FIELDS
        .iter()
        .copied()
        .filter(|k| !cfg.contains_key(*k))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "active_engine.json missing required fields for engine=vllm: {missing:?}"
        ));
    }

    let image = required_non_empty_str(cfg, "image")?;
    let model_path = required_non_empty_str(cfg, "model_path")?;
    let served_model_name = required_non_empty_str(cfg, "served_model_name")?;
    let host = required_non_empty_str(cfg, "host")?;
    let port = required_port(cfg)?;
    let gpu_mem = required_positive_number(cfg, "gpu_memory_utilization")?;
    let max_model_len = required_positive_int(cfg, "max_model_len")?;
    let mem_gb = required_positive_number(cfg, "container_memory_gb")?;
    let swap_gb = if cfg.contains_key("container_memory_swap_gb") {
        required_positive_number(cfg, "container_memory_swap_gb")?
    } else {
        mem_gb
    };

    let network_args = build_network_args(cfg, host, port)?;
    let env_args = build_env_args(cfg)?;
    let volume_args = build_volume_args(cfg)?;
    let extra_args = build_extra_args(cfg)?;

    let mut argv = vec![
        DOCKER_BIN.to_string(),
        "run".to_string(),
        "--rm".to_string(),
        "--name".to_string(),
        CONTAINER_NAME.to_string(),
        "--cgroup-parent".to_string(),
        CONTAINER_CGROUP_PARENT.to_string(),
    ];
    argv.extend(network_args);
    argv.push("--runtime".to_string());
    argv.push("nvidia".to_string());
    argv.extend(env_args);
    argv.extend(volume_args);
    argv.extend([
        "--memory".to_string(),
        format!("{mem_gb}g"),
        "--memory-swap".to_string(),
        format!("{swap_gb}g"),
        "--oom-score-adj".to_string(),
        "500".to_string(),
        image.to_string(),
        model_path.to_string(),
        "--served-model-name".to_string(),
        served_model_name.to_string(),
        "--gpu-memory-utilization".to_string(),
        gpu_mem.to_string(),
        "--max-model-len".to_string(),
        max_model_len.to_string(),
        "--host".to_string(),
        host.to_string(),
        "--port".to_string(),
        port.to_string(),
    ]);
    argv.extend(extra_args);
    Ok(argv)
}

fn run_serve(config_path: &str, dry_run: bool) -> ExitCode {
    let raw = match fs::read_to_string(config_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[gateway] failed to read {config_path}: {e}");
            return ExitCode::from(1);
        }
    };
    let cfg_val: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[gateway] invalid JSON in {config_path}: {e}");
            return ExitCode::from(1);
        }
    };
    let argv = match build_docker_argv(&cfg_val) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("[gateway] {e}");
            return ExitCode::from(1);
        }
    };

    if dry_run {
        let out = json!({ "ok": true, "argv": argv });
        println!("{}", serde_json::to_string(&out).expect("serialize argv"));
        return ExitCode::SUCCESS;
    }

    let served = cfg_val.get("served_model_name").and_then(Value::as_str).unwrap_or("");
    let host = cfg_val.get("host").and_then(Value::as_str).unwrap_or("");
    let port = cfg_val.get("port").and_then(Value::as_u64).unwrap_or(0);
    let network = cfg_val.get("network").and_then(Value::as_str).unwrap_or("host");
    eprintln!(
        "[gateway] engine=vllm served_model_name={served} host={host} port={port} network={network}"
    );

    let err = Command::new(&argv[0]).args(&argv[1..]).exec();
    eprintln!("[gateway] exec {} failed: {err}", argv[0]);
    ExitCode::from(1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LoopbackTarget {
    host_header: String,
    port: u16,
    base_path: String,
}

fn parse_loopback_url(raw: &str) -> Result<LoopbackTarget, String> {
    let rest = raw
        .strip_prefix("http://")
        .ok_or_else(|| format!("canario URL must use http:// loopback scheme, got {raw:?}"))?;

    if rest.contains('?') || rest.contains('#') {
        return Err(format!("canario URL must not contain query or fragment: {raw:?}"));
    }

    let (authority, path_part) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };

    if authority.is_empty() || authority.contains('@') {
        return Err(format!("canario URL has invalid authority: {raw:?}"));
    }

    let (host, port_str) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };

    if host != "127.0.0.1" && !host.eq_ignore_ascii_case("localhost") {
        return Err(format!(
            "canario URL rejected (non-loopback host {host:?}); only 127.0.0.1 or localhost is allowed"
        ));
    }

    let port = match port_str {
        None => 80u16,
        Some(p) => p
            .parse::<u16>()
            .ok()
            .filter(|&n| n >= 1)
            .ok_or_else(|| format!("canario URL has invalid port {p:?}"))?,
    };

    let base_path = path_part.trim_end_matches('/').to_string();
    Ok(LoopbackTarget {
        host_header: authority.to_string(),
        port,
        base_path,
    })
}

fn decode_chunked(mut input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let crlf = input.windows(2).position(|w| w == b"\r\n")?;
        let size_line = std::str::from_utf8(&input[..crlf]).ok()?;
        let size_hex = size_line.split(';').next()?.trim();
        let size = usize::from_str_radix(size_hex, 16).ok()?;
        input = &input[crlf + 2..];
        if size == 0 {
            return Some(out);
        }
        if input.len() < size + 2 || &input[size..size + 2] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&input[..size]);
        input = &input[size + 2..];
    }
}

fn http_request_json(target: &LoopbackTarget, method: &str, path: &str, body: Option<&Value>) -> Option<Value> {
    // Always dial literal 127.0.0.1 to prevent DNS or /etc/hosts redirection off loopback.
    let addr = SocketAddr::from(([127, 0, 0, 1], target.port));
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).ok()?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let payload = body.map(|v| serde_json::to_vec(v).ok()).flatten();
    let req_bytes = match &payload {
        None => format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
            target.host_header
        )
        .into_bytes(),
        Some(bytes) => {
            let mut head = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                target.host_header,
                bytes.len()
            )
            .into_bytes();
            head.extend_from_slice(bytes);
            head
        }
    };

    stream.write_all(&req_bytes).ok()?;
    let _ = stream.flush();

    let mut raw = Vec::new();
    let mut limited = stream.take((MAX_HTTP_RESPONSE_BYTES + 1) as u64);
    limited.read_to_end(&mut raw).ok()?;
    if raw.len() > MAX_HTTP_RESPONSE_BYTES {
        return None;
    }

    let sep = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let header_str = std::str::from_utf8(&raw[..sep]).ok()?;
    let body_raw = &raw[sep + 4..];

    let mut lines = header_str.split("\r\n");
    let status_line = lines.next()?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next()?;
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return None;
    }
    let status: u16 = parts.next()?.parse().ok()?;
    if !(200..300).contains(&status) {
        return None;
    }

    let is_chunked = lines.any(|line| {
        line.split_once(':').is_some_and(|(name, val)| {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
        })
    });

    let decoded_owned;
    let body_bytes: &[u8] = if is_chunked {
        decoded_owned = decode_chunked(body_raw)?;
        &decoded_owned
    } else {
        body_raw
    };

    let parsed: Value = serde_json::from_slice(body_bytes).ok()?;
    if parsed.is_object() {
        Some(parsed)
    } else {
        None
    }
}

/// Counts `:` delimiters belonging to the outermost JSON object so duplicate keys
/// (which `serde_json::Value` collapses) are detected fail-closed.
fn top_level_object_colons(raw: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escape = false;
    let mut colons = 0usize;
    for ch in raw.chars() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => depth += 1,
            '}' | ']' => depth = depth.checked_sub(1)?,
            ':' if depth == 1 => colons += 1,
            _ => {}
        }
    }
    if in_string || depth != 0 {
        return None;
    }
    Some(colons)
}

fn parse_unique_json_object(raw: &str) -> Option<Map<String, Value>> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let val: Value = serde_json::from_str(trimmed).ok()?;
    let obj = val.as_object()?.clone();
    let colons = top_level_object_colons(trimmed)?;
    if colons != obj.len() {
        return None;
    }
    Some(obj)
}

fn first_choice(resp: &Value) -> Option<&Map<String, Value>> {
    resp.get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_object)
}

fn total_tokens(resp: &Value) -> Option<i64> {
    resp.get("usage")
        .and_then(Value::as_object)
        .and_then(|u| u.get("total_tokens"))
        .and_then(Value::as_i64)
}

fn served_model_id(resp: &Value) -> Option<&str> {
    resp.get("data")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_object)
        .and_then(|obj| obj.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn json_number_equals_int(val: &Value, expected: i64) -> bool {
    if val.is_boolean() {
        return false;
    }
    if let Some(i) = val.as_i64() {
        return i == expected;
    }
    if let Some(f) = val.as_f64() {
        // Match exact integer representations such as 2.0 while avoiding rough float drift.
        if let Some(num) = val.as_number() {
            let s = num.to_string();
            if let Some((int_part, frac_part)) = s.split_once('.') {
                return int_part.parse::<i64>().ok() == Some(expected)
                    && frac_part.chars().all(|c| c == '0');
            }
        }
        return f == expected as f64;
    }
    false
}

fn probe_model(resp: Option<&Value>, expected: &str) -> Value {
    let Some(r) = resp else {
        return json!({
            "status": STATUS_NOT_COLLECTED,
            "reason": "/v1/models did not respond"
        });
    };
    let Some(served) = served_model_id(r) else {
        return json!({
            "status": STATUS_FAIL,
            "reason": "/v1/models returned no models",
            "served": Value::Null
        });
    };
    if served != expected {
        return json!({
            "status": STATUS_FAIL,
            "reason": format!("served {served:?} != expected {expected:?}"),
            "served": served
        });
    }
    json!({
        "status": STATUS_OK,
        "served": served,
        "expected": expected
    })
}

fn probe_json(resp: Option<&Value>) -> Value {
    let Some(r) = resp else {
        return json!({
            "status": STATUS_NOT_COLLECTED,
            "reason": "no response"
        });
    };
    let tokens = total_tokens(r);
    let ch = first_choice(r);
    let content = ch
        .and_then(|c| c.get("message"))
        .and_then(Value::as_object)
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str);

    let Some(txt) = content else {
        return json!({
            "status": STATUS_FAIL,
            "reason": "missing string message.content",
            "tokens": tokens
        });
    };
    let Some(obj) = parse_unique_json_object(txt) else {
        let preview: String = txt.chars().take(80).collect();
        return json!({
            "status": STATUS_FAIL,
            "reason": format!("failed to parse unique JSON object: {preview:?}"),
            "tokens": tokens
        });
    };
    let finish_reason = ch
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str);
    if finish_reason != Some("stop") {
        return json!({
            "status": STATUS_FAIL,
            "reason": format!("finish_reason={finish_reason:?}, expected \"stop\""),
            "tokens": tokens
        });
    }
    if obj.len() != 1 || obj.get("ok") != Some(&Value::Bool(true)) {
        let preview: String = txt.chars().take(80).collect();
        return json!({
            "status": STATUS_FAIL,
            "reason": format!("JSON differs from {{\"ok\": true}}: {preview:?}"),
            "tokens": tokens
        });
    }
    json!({
        "status": STATUS_OK,
        "tokens": tokens
    })
}

fn probe_tool(resp: Option<&Value>) -> Value {
    let Some(r) = resp else {
        return json!({
            "status": STATUS_NOT_COLLECTED,
            "reason": "no response"
        });
    };
    let tokens = total_tokens(r);
    let ch = first_choice(r);
    let finish_reason = ch
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str);
    let calls = ch
        .and_then(|c| c.get("message"))
        .and_then(Value::as_object)
        .and_then(|m| m.get("tool_calls"))
        .and_then(Value::as_array);
    let n_calls = calls.map_or(0, Vec::len);

    if n_calls == 0 {
        return json!({
            "status": STATUS_FAIL,
            "reason": format!("zero tool_calls (finish_reason={finish_reason:?})"),
            "finish_reason": finish_reason,
            "n_tool_calls": 0,
            "tokens": tokens
        });
    }

    let first_call = &calls.expect("checked non-empty")[0];
    let raw_args = first_call
        .get("function")
        .and_then(Value::as_object)
        .and_then(|f| f.get("arguments"))
        .and_then(Value::as_str);

    let Some(args_obj) = raw_args.and_then(parse_unique_json_object) else {
        return json!({
            "status": STATUS_FAIL,
            "reason": "invalid tool_call arguments JSON",
            "finish_reason": finish_reason,
            "n_tool_calls": n_calls,
            "tokens": tokens
        });
    };

    if finish_reason != Some("tool_calls") {
        return json!({
            "status": STATUS_FAIL,
            "reason": format!("finish_reason={finish_reason:?}, expected \"tool_calls\""),
            "finish_reason": finish_reason,
            "n_tool_calls": n_calls,
            "tokens": tokens
        });
    }

    let call_type = first_call.get("type").and_then(Value::as_str).unwrap_or("function");
    let fn_name = first_call
        .get("function")
        .and_then(Value::as_object)
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str);
    let valid_args = args_obj.len() == 2
        && args_obj.get("a").is_some_and(|v| json_number_equals_int(v, 2))
        && args_obj.get("b").is_some_and(|v| json_number_equals_int(v, 3));

    if n_calls != 1 || call_type != "function" || fn_name != Some("suma") || !valid_args {
        return json!({
            "status": STATUS_FAIL,
            "reason": "tool_call name or arguments differ from suma(2, 3)",
            "finish_reason": finish_reason,
            "n_tool_calls": n_calls,
            "tokens": tokens
        });
    }

    json!({
        "status": STATUS_OK,
        "finish_reason": finish_reason,
        "n_tool_calls": n_calls,
        "tokens": tokens
    })
}

fn evaluate_canario(
    models_resp: Option<&Value>,
    json_resp: Option<&Value>,
    tool_resp: Option<&Value>,
    expected_model: &str,
) -> Value {
    let model_p = probe_model(models_resp, expected_model);
    let json_p = probe_json(json_resp);
    let tool_p = probe_tool(tool_resp);

    let statuses = [
        model_p.get("status").and_then(Value::as_str).unwrap_or(STATUS_NOT_COLLECTED),
        json_p.get("status").and_then(Value::as_str).unwrap_or(STATUS_NOT_COLLECTED),
        tool_p.get("status").and_then(Value::as_str).unwrap_or(STATUS_NOT_COLLECTED),
    ];
    let overall = if statuses.contains(&STATUS_FAIL) {
        STATUS_FAIL
    } else if statuses.contains(&STATUS_NOT_COLLECTED) {
        STATUS_NOT_COLLECTED
    } else {
        STATUS_OK
    };

    let mut total = 0i64;
    let mut saw_tokens = false;
    for p in [&json_p, &tool_p] {
        if let Some(t) = p.get("tokens").and_then(Value::as_i64) {
            total += t;
            saw_tokens = true;
        }
    }

    json!({
        "overall_status": overall,
        "probes": {
            "model": model_p,
            "json": json_p,
            "tool": tool_p
        },
        "tokens": if saw_tokens { Value::from(total) } else { Value::Null }
    })
}

fn run_canario_round(target: &LoopbackTarget, expected_model: &str) -> Value {
    let t0 = Instant::now();
    let models_path = format!("{}/v1/models", target.base_path);
    let chat_path = format!("{}/v1/chat/completions", target.base_path);

    let models_resp = http_request_json(target, "GET", &models_path, None);
    let mut json_resp = None;
    let mut tool_resp = None;

    if let Some(ref m) = models_resp
        && let Some(served) = served_model_id(m)
    {
        // max_tokens 512/256 gives reasoning models headroom before final content.
        let json_body = json!({
            "model": served,
            "messages": [{
                "role": "user",
                "content": "Responde exactamente con este JSON y nada mas: {\"ok\": true}"
            }],
            "temperature": 0,
            "max_tokens": 512
        });
        json_resp = http_request_json(target, "POST", &chat_path, Some(&json_body));

        let tool_body = json!({
            "model": served,
            "messages": [{
                "role": "user",
                "content": "Usa la herramienta suma para sumar 2 y 3."
            }],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "suma",
                    "description": "Suma dos numeros",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "a": { "type": "number" },
                            "b": { "type": "number" }
                        },
                        "required": ["a", "b"]
                    }
                }
            }],
            "tool_choice": "auto",
            "temperature": 0,
            "max_tokens": 256
        });
        tool_resp = http_request_json(target, "POST", &chat_path, Some(&tool_body));
    }

    let mut result = evaluate_canario(
        models_resp.as_ref(),
        json_resp.as_ref(),
        tool_resp.as_ref(),
        expected_model,
    );
    let latency_s = (t0.elapsed().as_secs_f64() * 1000.0).round() / 1000.0;
    let obj = result.as_object_mut().expect("object");
    obj.insert("latency_s".to_string(), json!(latency_s));
    obj.insert("expected_model".to_string(), json!(expected_model));
    result
}

fn format_probe_line(name: &str, probe: &Value) -> String {
    let status = probe.get("status").and_then(Value::as_str).unwrap_or(STATUS_NOT_COLLECTED);
    let mut details = Vec::new();
    if let Some(s) = probe.get("served").and_then(Value::as_str) {
        details.push(format!("served={s}"));
    }
    if let Some(s) = probe.get("expected").and_then(Value::as_str) {
        details.push(format!("expected={s}"));
    }
    if let Some(s) = probe.get("finish_reason").and_then(Value::as_str) {
        details.push(format!("finish_reason={s}"));
    }
    if let Some(n) = probe.get("n_tool_calls").and_then(Value::as_u64) {
        details.push(format!("n_tool_calls={n}"));
    }
    if let Some(t) = probe.get("tokens").and_then(Value::as_i64) {
        details.push(format!("tokens={t}"));
    }
    if let Some(r) = probe.get("reason").and_then(Value::as_str) {
        details.push(format!("reason={r}"));
    }
    if details.is_empty() {
        format!("  {name}: {status}")
    } else {
        format!("  {name}: {status} ({})", details.join(" "))
    }
}

fn run_canario(url: &str, model: &str, json_out: bool) -> ExitCode {
    let target = match parse_loopback_url(url) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[canario] {e}");
            return ExitCode::from(1);
        }
    };

    let mut report = run_canario_round(&target, model);
    report
        .as_object_mut()
        .expect("object")
        .insert("url".to_string(), json!(url));

    let overall = report
        .get("overall_status")
        .and_then(Value::as_str)
        .unwrap_or(STATUS_NOT_COLLECTED);

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report).expect("serialize report"));
    } else {
        let latency = report.get("latency_s").and_then(Value::as_f64).unwrap_or(0.0);
        let tokens = match report.get("tokens").and_then(Value::as_i64) {
            Some(t) => format!(" tokens={t}"),
            None => String::new(),
        };
        println!("overall: {overall} (latency={latency:.3}s{tokens})");
        let probes = report.get("probes").and_then(Value::as_object).expect("probes");
        for name in ["model", "json", "tool"] {
            if let Some(p) = probes.get(name) {
                println!("{}", format_probe_line(name, p));
            }
        }
    }

    match overall {
        STATUS_OK => ExitCode::SUCCESS,
        STATUS_FAIL => ExitCode::from(1),
        _ => ExitCode::from(2),
    }
}

fn main() -> ExitCode {
    match parse_args(env::args().skip(1)) {
        Ok(CliCommand::Help) => {
            print!("{}", usage());
            ExitCode::SUCCESS
        }
        Ok(CliCommand::Serve {
            config_path,
            dry_run,
        }) => run_serve(&config_path, dry_run),
        Ok(CliCommand::Canario {
            url,
            model,
            json_out,
        }) => run_canario(&url, &model, json_out),
        Err(e) => {
            eprintln!("[bb-gateway] {e}\n{}", usage());
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    fn base_vllm_cfg() -> Value {
        json!({
            "engine": "vllm",
            "image": "vllm/vllm-openai:latest",
            "model_path": "/models/llmlocal",
            "served_model_name": "llmlocal",
            "host": "127.0.0.1",
            "port": 8000,
            "gpu_memory_utilization": 0.9,
            "max_model_len": 8192,
            "container_memory_gb": 32
        })
    }

    #[test]
    fn valid_host_mode_builds_docker_argv() {
        let argv = build_docker_argv(&base_vllm_cfg()).expect("valid host config");
        assert_eq!(argv[0], "/usr/bin/docker");
        assert!(argv.windows(2).any(|w| w == ["--network", "host"]));
        assert!(argv.windows(2).any(|w| w == ["--name", "llmlocal"]));
        assert!(argv.windows(2).any(|w| w == ["--cgroup-parent", "bbllmlocal.slice"]));
        assert!(argv.windows(2).any(|w| w == ["-e", "NVIDIA_VISIBLE_DEVICES=all"]));
        assert!(argv.windows(2).any(|w| w == ["-v", "/srv/ai/models:/models"]));
        assert!(argv.windows(2).any(|w| w == ["--memory", "32g"]));
        assert!(argv.windows(2).any(|w| w == ["--memory-swap", "32g"]));
        assert_eq!(argv.windows(2).filter(|w| w == &["--oom-score-adj", "500"]).count(), 1);
        assert!(argv.windows(2).any(|w| w == ["--served-model-name", "llmlocal"]));
    }

    #[test]
    fn valid_bridge_loopback_mode_publishes_loopback_only() {
        let mut cfg = base_vllm_cfg();
        cfg["network"] = json!("bridge_loopback");
        cfg["host"] = json!("0.0.0.0");
        cfg["env"] = json!({ "VLLM_HOST_IP": "127.0.0.1" });
        cfg["extra_volumes"] = json!(["/srv/ai/cache:/cache:ro"]);
        cfg["extra_args"] = json!(["--enforce-eager"]);

        let argv = build_docker_argv(&cfg).expect("valid bridge_loopback config");
        assert!(argv.windows(2).any(|w| w == ["-p", "127.0.0.1:8000:8000"]));
        assert!(!argv.windows(2).any(|w| w == ["--network", "host"]));
        assert!(argv.windows(2).any(|w| w == ["-e", "VLLM_HOST_IP=127.0.0.1"]));
        assert!(argv.windows(2).any(|w| w == ["-v", "/srv/ai/cache:/cache:ro"]));
        assert_eq!(argv.last().map(String::as_str), Some("--enforce-eager"));
    }

    #[test]
    fn bridge_loopback_rejects_non_wildcard_container_bind() {
        let mut cfg = base_vllm_cfg();
        cfg["network"] = json!("bridge_loopback");
        cfg["host"] = json!("127.0.0.1");
        let err = build_docker_argv(&cfg).expect_err("must reject 127.0.0.1 in bridge_loopback");
        assert!(err.contains("0.0.0.0"), "unexpected error: {err}");
    }

    #[test]
    fn invalid_network_mode_fails_closed() {
        let mut cfg = base_vllm_cfg();
        cfg["network"] = json!("bridge");
        let err = build_docker_argv(&cfg).expect_err("unknown network mode must fail");
        assert!(err.contains("unknown 'network'"), "unexpected error: {err}");
    }

    #[test]
    fn missing_required_fields_fail_closed() {
        let mut cfg = base_vllm_cfg();
        cfg.as_object_mut().unwrap().remove("image");
        cfg.as_object_mut().unwrap().remove("port");
        let err = build_docker_argv(&cfg).expect_err("missing fields must fail");
        assert!(err.contains("image") && err.contains("port"), "unexpected error: {err}");

        let mut bad_engine = base_vllm_cfg();
        bad_engine["engine"] = json!("ollama");
        assert!(build_docker_argv(&bad_engine).is_err());

        let mut bad_swap = base_vllm_cfg();
        bad_swap["container_memory_swap_gb"] = json!(0);
        assert!(build_docker_argv(&bad_swap).is_err());

        let mut bad_env = base_vllm_cfg();
        bad_env["env"] = json!({ "BAD": 123 });
        assert!(build_docker_argv(&bad_env).is_err());
    }

    #[test]
    fn canario_rejects_non_loopback_urls() {
        for url in [
            "http://example.com:8000",
            "http://192.168.1.10:8000",
            "http://0.0.0.0:8000",
            "http://127.0.0.2:8000",
            "https://127.0.0.1:8000",
            "http://127.0.0.1@evil.com:8000",
            "http://[::1]:8000",
            "http://127.0.0.1:8000?x=1",
        ] {
            assert!(parse_loopback_url(url).is_err(), "expected rejection for {url}");
        }

        assert_eq!(
            parse_loopback_url("http://127.0.0.1:8000").unwrap(),
            LoopbackTarget {
                host_header: "127.0.0.1:8000".to_string(),
                port: 8000,
                base_path: String::new(),
            }
        );
        assert_eq!(
            parse_loopback_url("http://localhost:9000/").unwrap(),
            LoopbackTarget {
                host_header: "localhost:9000".to_string(),
                port: 9000,
                base_path: String::new(),
            }
        );
    }

    fn write_http_json(stream: &mut TcpStream, body: &str, chunked: bool) {
        if chunked {
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
        } else {
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
        }
        stream.flush().unwrap();
    }

    #[test]
    fn canario_mock_server_returns_ok_and_checks_max_tokens_512() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let handle = thread::spawn(move || {
            for idx in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut body).unwrap();
                }

                match idx {
                    0 => {
                        assert!(req_line.starts_with("GET /v1/models "));
                        write_http_json(&mut stream, r#"{"data":[{"id":"llmlocal"}]}"#, false);
                    }
                    1 => {
                        assert!(req_line.starts_with("POST /v1/chat/completions "));
                        let req_json: Value = serde_json::from_slice(&body).unwrap();
                        assert_eq!(req_json["max_tokens"], 512);
                        write_http_json(
                            &mut stream,
                            r#"{"choices":[{"message":{"content":"{\"ok\": true}"},"finish_reason":"stop"}],"usage":{"total_tokens":185}}"#,
                            true,
                        );
                    }
                    2 => {
                        assert!(req_line.starts_with("POST /v1/chat/completions "));
                        write_http_json(
                            &mut stream,
                            r#"{"choices":[{"message":{"tool_calls":[{"type":"function","function":{"name":"suma","arguments":"{\"a\": 2, \"b\": 3}"}}]},"finish_reason":"tool_calls"}],"usage":{"total_tokens":210}}"#,
                            false,
                        );
                    }
                    _ => unreachable!(),
                }
            }
        });

        let target = parse_loopback_url(&format!("http://127.0.0.1:{port}")).unwrap();
        let report = run_canario_round(&target, "llmlocal");
        handle.join().unwrap();

        assert_eq!(hits.load(Ordering::SeqCst), 3);
        assert_eq!(report["overall_status"], "OK");
        assert_eq!(report["probes"]["model"]["status"], "OK");
        assert_eq!(report["probes"]["json"]["status"], "OK");
        assert_eq!(report["probes"]["tool"]["status"], "OK");
        assert_eq!(report["tokens"], 395);
    }

    #[test]
    fn canario_unreachable_server_returns_not_collected() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let target = parse_loopback_url(&format!("http://127.0.0.1:{port}")).unwrap();
        let report = run_canario_round(&target, "llmlocal");
        assert_eq!(report["overall_status"], "NOT_COLLECTED");
        assert_eq!(report["probes"]["model"]["status"], "NOT_COLLECTED");
        assert_eq!(report["probes"]["json"]["status"], "NOT_COLLECTED");
        assert_eq!(report["probes"]["tool"]["status"], "NOT_COLLECTED");
    }

    #[test]
    fn canario_model_503_skips_chat_probes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            stream
                .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
        });

        let target = parse_loopback_url(&format!("http://127.0.0.1:{port}")).unwrap();
        let report = run_canario_round(&target, "llmlocal");
        handle.join().unwrap();

        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(report["overall_status"], "NOT_COLLECTED");
    }

    #[test]
    fn canario_rejects_duplicate_json_keys_and_wrong_finish_reason() {
        let models = json!({"data": [{"id": "llmlocal"}]});
        let dup_json = json!({
            "choices": [{"message": {"content": r#"{"ok": false, "ok": true}"#}, "finish_reason": "stop"}]
        });
        let stop_tool = json!({
            "choices": [{"message": {"tool_calls": [{"type": "function", "function": {"name": "suma", "arguments": r#"{"a":2,"b":3}"#}}]}, "finish_reason": "stop"}]
        });

        assert_eq!(probe_model(Some(&models), "other")["status"], "FALLA");
        assert_eq!(probe_json(Some(&dup_json))["status"], "FALLA");
        assert_eq!(probe_tool(Some(&stop_tool))["status"], "FALLA");
    }

    #[test]
    fn default_canario_model_is_llmlocal() {
        let cmd = parse_args(["canario".to_string()]).unwrap();
        match cmd {
            CliCommand::Canario { url, model, json_out } => {
                assert_eq!(url, "http://127.0.0.1:8000");
                assert_eq!(model, "llmlocal");
                assert!(!json_out);
            }
            _ => panic!("expected Canario"),
        }
    }
}
