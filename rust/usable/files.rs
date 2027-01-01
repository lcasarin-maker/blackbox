//! Reads and appends that a planted link or FIFO cannot redirect or hang.

use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// No file this daemon reads is larger; a longer one is an error, never a shortened answer.
const READ_CAP: u64 = 4 * 1024 * 1024;

fn regular(file: File) -> io::Result<File> {
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ))
    }
}

/// Bytes of a regular file, never through a final symlink and never blocking on a FIFO.
pub fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let file = regular(
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?,
    )?;
    let mut out = Vec::new();
    file.take(READ_CAP + 1).read_to_end(&mut out)?;
    if out.len() as u64 > READ_CAP {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file too large"));
    }
    Ok(out)
}

pub fn read_text(path: &Path) -> io::Result<String> {
    String::from_utf8(read_bytes(path)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Separate an interrupted row before appending a JSON line. The caller holds the owner's filesystem
/// identity, so what it creates belongs to that user.
pub fn append_jsonl(path: &Path, obj: &Value) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent directory"))?;
    fs::create_dir_all(parent)?;
    let mut line = serde_json::to_string(obj)?;
    line.push('\n');
    let mut file = regular(
        OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .mode(0o644)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?,
    )?;
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            file.write_all(b"\n")?;
        }
    }
    file.write_all(line.as_bytes())
}

/// `(YYYY-MM-DDTHH:MM:SS+hhmm, YYYY-MM-DD)` in local time.
pub fn format_time_iso_and_day() -> (String, String) {
    // SAFETY: `tm` is plain data that localtime_r fills; the buffer length matches.
    unsafe {
        let mut now: libc::time_t = 0;
        libc::time(&mut now);
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        let mut ts_buf = [0u8; 32];
        let ts_fmt = c"%Y-%m-%dT%H:%M:%S%z";
        let ts_len = libc::strftime(
            ts_buf.as_mut_ptr().cast(),
            ts_buf.len(),
            ts_fmt.as_ptr(),
            &tm,
        );
        let ts = if ts_len > 0 {
            String::from_utf8_lossy(&ts_buf[..ts_len]).into_owned()
        } else {
            "1970-01-01T00:00:00+0000".to_owned()
        };
        let day = ts.get(..10).unwrap_or("1970-01-01").to_owned();
        (ts, day)
    }
}
