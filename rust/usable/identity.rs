//! Who the daemon acts as on user-owned ground.
//!
//! The unit runs as root. Code from the checkout and `xset` run with the uid, gid and groups of
//! the owner of the data directory, and the auxiliary threads adopt that filesystem identity, so
//! nothing the user controls is executed or written with root's authority.

use super::files::append_jsonl;
use serde_json::Value;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub uid: u32,
    pub gid: u32,
    pub groups: Vec<libc::gid_t>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    /// Unprivileged daemon: nothing to drop.
    Own,
    /// Root daemon, data owned by a user: run and write as that user.
    As(Identity),
    /// Root daemon, data owned by root: write, run nothing on the user's behalf.
    RootData,
    /// Root daemon, data path that crosses users or cannot be read: neither write nor run.
    Untrusted(String),
}

impl Access {
    pub fn resolve(data: &Path) -> Self {
        // SAFETY: geteuid cannot fail.
        Self::for_daemon(unsafe { libc::geteuid() }, data)
    }

    pub fn for_daemon(euid: u32, data: &Path) -> Self {
        if euid != 0 {
            return Self::Own;
        }
        match owner_of(data) {
            Ok((0, _)) => Self::RootData,
            Ok((uid, gid)) => Self::As(identity_of(uid, gid)),
            Err(why) => Self::Untrusted(why),
        }
    }

    /// Makes `command` run as the data owner. Refused when there is no such user to run as.
    pub fn apply(&self, command: &mut Command) -> Result<(), String> {
        match self {
            Self::Own => Ok(()),
            Self::As(identity) => {
                let identity = identity.clone();
                // SAFETY: only async-signal-safe system calls run between fork and exec.
                unsafe {
                    command.pre_exec(move || {
                        check(libc::setgroups(
                            identity.groups.len(),
                            identity.groups.as_ptr(),
                        ))?;
                        check(libc::setgid(identity.gid))?;
                        check(libc::setuid(identity.uid))
                    });
                }
                Ok(())
            }
            Self::RootData => Err("the data directory belongs to root".to_owned()),
            Self::Untrusted(why) => Err(why.clone()),
        }
    }

    /// Takes the owner's filesystem identity on the calling thread only. Signals keep using the
    /// effective uid, so the thread can still kill what it must.
    pub fn adopt_on_this_thread(&self) -> Result<(), String> {
        let Self::As(identity) = self else {
            return Ok(());
        };
        // The raw system call changes this thread only; the libc wrapper would change them all.
        // SAFETY: the pointer and the length describe the same live vector.
        let groups = unsafe {
            libc::syscall(
                libc::SYS_setgroups,
                identity.groups.len(),
                identity.groups.as_ptr(),
            )
        };
        if groups != 0 {
            return Err(format!("setgroups: {}", io::Error::last_os_error()));
        }
        // SAFETY: plain system calls; u32::MAX is never a valid id, so the second call only reads.
        let now = unsafe {
            libc::setfsgid(identity.gid);
            libc::setfsuid(identity.uid);
            (libc::setfsuid(u32::MAX), libc::setfsgid(u32::MAX))
        };
        if (now.0 as u32, now.1 as u32) != (identity.uid, identity.gid) {
            return Err(format!(
                "setfsuid/setfsgid to {} did not take",
                identity.uid
            ));
        }
        Ok(())
    }

    /// The only way this daemon writes its records.
    pub fn append(&self, path: &Path, obj: &Value) -> io::Result<()> {
        match self {
            Self::Untrusted(why) => {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, why.clone()))
            }
            _ => append_jsonl(path, obj),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Own => "the daemon's own user".to_owned(),
            Self::As(id) => format!("uid={} gid={} groups={:?}", id.uid, id.gid, id.groups),
            Self::RootData => "root data directory: no checkout code, no xset".to_owned(),
            Self::Untrusted(why) => format!("untrusted data path ({why}): no writes, no children"),
        }
    }
}

fn check(rc: libc::c_int) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Owner of `data`, or of its nearest existing ancestor. Every component of the path as written
/// must belong to root or to that owner: a link that leads into someone else's tree would
/// otherwise choose whom the checkout code runs as.
pub fn owner_of(data: &Path) -> Result<(u32, u32), String> {
    if !data.is_absolute() {
        return Err(format!("{} is not absolute", data.display()));
    }
    let mut prefix = PathBuf::new();
    let mut link_owners = Vec::new();
    let mut owner = (0, 0);
    for component in data.components() {
        prefix.push(component);
        let entry = match std::fs::symlink_metadata(&prefix) {
            Ok(entry) => entry,
            Err(err) if err.kind() == io::ErrorKind::NotFound => break,
            Err(err) => return Err(format!("{}: {err}", prefix.display())),
        };
        link_owners.push(entry.uid());
        let target =
            std::fs::metadata(&prefix).map_err(|err| format!("{}: {err}", prefix.display()))?;
        owner = (target.uid(), target.gid());
    }
    if let Some(other) = link_owners.iter().find(|u| **u != 0 && **u != owner.0) {
        return Err(format!(
            "{} crosses from uid {other} to uid {}",
            data.display(),
            owner.0
        ));
    }
    Ok(owner)
}

/// Primary and supplementary groups from the user database; the directory's group otherwise.
fn identity_of(uid: u32, dir_gid: u32) -> Identity {
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: `passwd` is plain data that getpwuid_r fills.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call and the buffer length matches.
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if rc != 0 || found.is_null() {
        return Identity {
            uid,
            gid: dir_gid,
            groups: vec![dir_gid],
        };
    }
    let mut groups = vec![0 as libc::gid_t; 256];
    let mut count = groups.len() as libc::c_int;
    // SAFETY: `pw_name` points into `buffer`, which is still alive; `count` holds the capacity.
    let listed =
        unsafe { libc::getgrouplist(entry.pw_name, entry.pw_gid, groups.as_mut_ptr(), &mut count) };
    groups.truncate(if listed < 0 { 0 } else { count.max(0) as usize });
    if groups.is_empty() {
        groups.push(entry.pw_gid);
    }
    Identity {
        uid,
        gid: entry.pw_gid,
        groups,
    }
}
