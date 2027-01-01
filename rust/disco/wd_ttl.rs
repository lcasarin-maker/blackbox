//! Read-only TTL and `EXPIRES` check for WD Elements staging and quarantine directories.

use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_WD_ROOT: &str = "/mnt/elements";
const DEFAULT_TTL_DAYS: u64 = 30;
const BUCKETS: [(&str, &str); 2] = [
    ("staging-pre-reset", "respaldos/staging-pre-reset"),
    ("cuarentena", "extension/archive/cuarentena"),
];

fn parse_expires_day(raw: &str) -> Option<(i64, String)> {
    let line = raw.lines().next()?.trim();
    if line.len() != 10 {
        return None;
    }
    let b = line.as_bytes();
    if b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let year: i64 = line[0..4].parse().ok()?;
    let month: u32 = line[5..7].parse().ok()?;
    let day: u32 = line[8..10].parse().ok()?;
    if !line[0..4].bytes().all(|c| c.is_ascii_digit())
        || !line[5..7].bytes().all(|c| c.is_ascii_digit())
        || !line[8..10].bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let epoch_day = super::crash_trend::days_from_civil(year, month, day)?;
    Some((epoch_day, line.to_string()))
}

fn is_wd_mounted(wd_root: &Path) -> bool {
    let Ok(meta) = fs::metadata(wd_root) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    // For the default mountpoint, an empty directory sharing `/mnt`'s device means the disk is unmounted.
    if wd_root == Path::new(DEFAULT_WD_ROOT)
        && let Some(parent) = wd_root.parent()
        && let Ok(parent_meta) = fs::metadata(parent)
        && meta.dev() == parent_meta.dev()
    {
        return false;
    }
    true
}

/// Inspect WD staging and quarantine buckets without modifying or deleting anything.
pub fn check(wd_root: &Path, ttl_days: u64, now_secs: u64) -> Value {
    if !is_wd_mounted(wd_root) {
        return json!({
            "wd_mounted": false,
            "ttl_days": ttl_days,
            "expired": [],
            "count": 0,
        });
    }

    let today_day = (now_secs / 86_400) as i64;
    let ttl_secs = ttl_days.saturating_mul(86_400);
    let mut expired = Vec::new();

    for (bucket, rel_path) in BUCKETS {
        let dir = wd_root.join(rel_path);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || (!meta.is_dir() && !meta.is_file()) {
                continue;
            }
            if meta.is_dir() && fs::symlink_metadata(path.join("PRORROGA")).is_ok() {
                continue;
            }
            if meta.is_dir()
                && let Ok(raw) = fs::read_to_string(path.join("EXPIRES"))
                && let Some((expires_day, expires_str)) = parse_expires_day(&raw)
            {
                if expires_day <= today_day {
                    expired.push(json!({
                        "path": path.to_string_lossy(),
                        "bucket": bucket,
                        "reason": "expires_file",
                        "expires": expires_str,
                    }));
                }
                continue;
            }
            let age_secs = (now_secs as i64).saturating_sub(meta.mtime()).max(0) as u64;
            if age_secs > ttl_secs {
                expired.push(json!({
                    "path": path.to_string_lossy(),
                    "bucket": bucket,
                    "reason": "ttl",
                    "age_days": age_secs / 86_400,
                }));
            }
        }
    }

    expired.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    let count = expired.len();
    json!({
        "wd_mounted": true,
        "ttl_days": ttl_days,
        "expired": expired,
        "count": count,
    })
}

pub fn cli(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let mut wd_root = PathBuf::from(DEFAULT_WD_ROOT);
    let mut ttl_days = DEFAULT_TTL_DAYS;
    let mut as_json = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--json") => as_json = true,
            Some("--wd-root") => match args.next() {
                Some(value) => wd_root = PathBuf::from(value),
                None => return super::usage(),
            },
            Some("--ttl-days") => match args.next().and_then(|v| v.to_str()?.parse::<u64>().ok()) {
                Some(value) => ttl_days = value,
                None => return super::usage(),
            },
            _ => return super::usage(),
        }
    }
    let now_secs = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs(),
        Err(_) => {
            eprintln!("bb-disco wd-ttl: clock before Unix epoch");
            return ExitCode::from(2);
        }
    };
    let report = check(&wd_root, ttl_days, now_secs);
    if as_json {
        println!("{report}");
    } else {
        println!(
            "wd_mounted={} ttl_days={} count={}",
            report["wd_mounted"].as_bool().unwrap_or(false),
            ttl_days,
            report["count"].as_u64().unwrap_or(0)
        );
    }
    ExitCode::SUCCESS
}
