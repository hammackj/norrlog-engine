//! Which process holds a port, for a daemon that cannot say so yet.
//!
//! A daemon binds its port before its initial parse and answers nothing
//! until that is done, which on a long log takes minutes. A restart asked
//! for in that window (another log, the other game) needs the pid to stop
//! it, and `/api/hello` is where the pid comes from. So the daemon writes it
//! here too, the moment it has the port, and a restart that meets a busy
//! daemon reads it from here.
//!
//! # The contract
//!
//! - The file lives in [`runtime_dir`], a directory only this user can
//!   write: `$XDG_RUNTIME_DIR` where it is set, otherwise a `norrlog-<uid>`
//!   directory in the temp directory, created mode 0700 and refused if it
//!   is a link or belongs to anyone else. (On Windows the temp directory is
//!   already the user's own.)
//! - It is written whole and moved into place, so a reader sees the old
//!   record or the new one, never half of one, and a link planted at the
//!   path is replaced, not followed.
//! - It records the pid and, where the system says (Linux), when that
//!   process started. [`holder`] answers only for a running process with
//!   the daemon's name and, where recorded, a start time it can read again
//!   and that matches: a pid the system has since given to something else
//!   is not taken for the daemon. On Linux the start time is required:
//!   [`write()`] fails if it cannot be read, and [`holder`] ignores a record
//!   without one.
//! - What it cannot prove is that the process still holds the port. A
//!   caller asks only when the port is busy, and should stop the process it
//!   gets only for that reason.

use std::path::{Path, PathBuf};

/// The directory pid files live in: this user's own. See the module docs.
pub fn runtime_dir() -> std::io::Result<PathBuf> {
    #[cfg(unix)]
    {
        if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
            if d.is_absolute() && owned_private_dir(&d).is_ok() {
                return Ok(d);
            }
        }
        let d = std::env::temp_dir().join(format!("norrlog-{}", unsafe_free_uid()));
        match std::fs::create_dir(&d) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        {
            use std::os::unix::fs::PermissionsExt as _;
            let m = std::fs::symlink_metadata(&d)?;
            if m.file_type().is_dir() && owned_by_me(&m) {
                std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        owned_private_dir(&d)?;
        Ok(d)
    }
    #[cfg(not(unix))]
    {
        Ok(std::env::temp_dir())
    }
}

/// Where the daemon on `port` writes its pid.
pub fn path(port: u16) -> std::io::Result<PathBuf> {
    Ok(path_in(&runtime_dir()?, port))
}

fn path_in(dir: &Path, port: u16) -> PathBuf {
    dir.join(format!("norrlogd-{port}.pid"))
}

/// Record this process as the daemon on `port`.
pub fn write(port: u16) -> std::io::Result<()> {
    write_in(&runtime_dir()?, port)
}

fn write_in(dir: &Path, port: u16) -> std::io::Result<()> {
    let me = std::process::id();
    let record = match started(me) {
        Some(t) => format!("{me} {t}\n"),
        // Where the system keeps start times, a record without one could
        // never be verified, and holder refuses it: say so here.
        None if STARTS_KNOWN => {
            return Err(std::io::Error::other(format!(
                "cannot read when process {me} started, so it cannot be recorded"
            )))
        }
        None => format!("{me}\n"),
    };
    let tmp = dir.join(format!(".norrlogd-{port}.{me}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    let result = (|| {
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(record.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, path_in(dir, port))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// The norrlogd recorded for `port`, if the record is trustworthy and names
/// one that is running. See the module docs for what that means.
pub fn holder(port: u16) -> Option<u32> {
    holder_in(&runtime_dir().ok()?, port)
}

fn holder_in(dir: &Path, port: u16) -> Option<u32> {
    holder_with(dir, port, is_norrlogd, started)
}

/// [`holder_in`] with the process lookups passed in, so every outcome of
/// them can be tested.
fn holder_with(
    dir: &Path,
    port: u16,
    is_daemon: impl Fn(u32) -> bool,
    started: impl Fn(u32) -> Option<u64>,
) -> Option<u32> {
    let at = path_in(dir, port);
    let meta = std::fs::symlink_metadata(&at).ok()?;
    if !meta.file_type().is_file() || meta.len() > 64 {
        return None;
    }
    #[cfg(unix)]
    if !owned_by_me(&meta) {
        return None;
    }
    let text = std::fs::read_to_string(&at).ok()?;
    let mut parts = text.split_whitespace();
    let pid: u32 = parts.next()?.parse().ok()?;
    let recorded: Option<u64> = match parts.next() {
        Some(t) => Some(t.parse().ok()?),
        None => None,
    };
    if parts.next().is_some() || !is_daemon(pid) {
        return None;
    }
    match recorded {
        // The pid is the daemon only if it provably started when recorded:
        // a different start is a reused pid, and one that cannot be read
        // now proves nothing.
        Some(then) => (started(pid) == Some(then)).then_some(pid),
        // Where start times are kept, every record carries one (write_in
        // refuses otherwise), so a record without one is not trusted.
        None => (!STARTS_KNOWN).then_some(pid),
    }
}

/// Whether this system records when a process started ([`started`]).
const STARTS_KNOWN: bool = cfg!(target_os = "linux");

/// When `pid` started, in the kernel's clock ticks since boot: with the
/// pid, an identity no later process can share. Linux only.
#[cfg(target_os = "linux")]
fn started(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name, field 2, is in parentheses and may hold spaces;
    // field 22, starttime, is the 20th after the closing one.
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(not(target_os = "linux"))]
fn started(_pid: u32) -> Option<u64> {
    None
}

#[cfg(unix)]
fn unsafe_free_uid() -> u32 {
    // SAFETY: getuid takes no arguments, touches no memory and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(unix)]
fn owned_by_me(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    m.uid() == unsafe_free_uid()
}

/// `dir` is a real directory (not a link), this user's, and nobody else
/// can write in it.
#[cfg(unix)]
fn owned_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    let m = std::fs::symlink_metadata(dir)?;
    if !m.file_type().is_dir() || !owned_by_me(&m) || m.mode() & 0o022 != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "{} is not a directory only this user can write",
                dir.display()
            ),
        ));
    }
    Ok(())
}

fn named_norrlogd(name: &str) -> bool {
    let name = name.trim().trim_end_matches(".exe");
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    name == crate::IDENTITY || name == crate::OLD_IDENTITY
}

#[cfg(target_os = "linux")]
fn is_norrlogd(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| named_norrlogd(&c))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn is_norrlogd(pid: u32) -> bool {
    std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .stdin(std::process::Stdio::null())
        .output()
        .is_ok_and(|o| named_norrlogd(&String::from_utf8_lossy(&o.stdout)))
}

#[cfg(windows)]
fn is_norrlogd(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    // `"norrlogd.exe","1234",...`, or a line saying there is no such task.
    std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .stdin(std::process::Stdio::null())
        .creation_flags(0x0800_0000)
        .output()
        .is_ok_and(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split(',')
                .next()
                .is_some_and(|n| named_norrlogd(n.trim_matches('"')))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_norrlogd_is_named() {
        assert!(named_norrlogd("norrlogd\n"));
        assert!(named_norrlogd("/usr/bin/norrlogd"));
        assert!(named_norrlogd("C:\\Program Files\\Norrlog\\norrlogd.exe"));
        assert!(named_norrlogd("eqlparserd"));
        assert!(!named_norrlogd("norrlog"));
        assert!(!named_norrlogd("firefox"));
        assert!(!named_norrlogd(""));
    }

    /// A directory of the test's own, so nothing touches the real one.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("norrlog-pid-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_record_naming_some_other_process_is_ignored() {
        let d = scratch("other");
        // This test runner's own pid, which is not a norrlogd.
        write_in(&d, 1).unwrap();
        let text = std::fs::read_to_string(path_in(&d, 1)).unwrap();
        assert!(text.starts_with(&std::process::id().to_string()));
        assert_eq!(holder_in(&d, 1), None);
        for junk in ["not a pid", "", "1 2 3", "1 x"] {
            std::fs::write(path_in(&d, 1), junk).unwrap();
            assert_eq!(holder_in(&d, 1), None, "{junk:?}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn writing_replaces_a_planted_link_instead_of_following_it() {
        let d = scratch("link");
        let target = d.join("victim");
        std::fs::write(&target, "keep me").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, path_in(&d, 2)).unwrap();
            assert_eq!(holder_in(&d, 2), None, "a link is never read");
        }
        write_in(&d, 2).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep me");
        assert!(std::fs::symlink_metadata(path_in(&d, 2))
            .unwrap()
            .file_type()
            .is_file());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A recorded start time is trusted only when it can be read again
    /// and matches. A lookup that failed used to skip the comparison and
    /// return the pid unverified.
    #[test]
    fn a_recorded_start_must_be_read_again_and_match() {
        let d = scratch("start");
        let daemon = |_| true;
        let at = |t: Option<u64>| move |_| t;
        std::fs::write(path_in(&d, 3), "4242 777\n").unwrap();
        assert_eq!(holder_with(&d, 3, daemon, at(Some(777))), Some(4242));
        assert_eq!(holder_with(&d, 3, daemon, at(Some(778))), None, "reused");
        assert_eq!(holder_with(&d, 3, daemon, at(None)), None, "unreadable");
        assert_eq!(holder_with(&d, 3, |_| false, at(Some(777))), None);

        // A record with no start time: normal where none is kept, refused
        // where every record must have one.
        std::fs::write(path_in(&d, 3), "4242\n").unwrap();
        let tokenless = holder_with(&d, 3, daemon, at(Some(777)));
        assert_eq!(tokenless, (!STARTS_KNOWN).then_some(4242));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_start_time_is_read_for_a_running_process() {
        assert!(started(std::process::id()).is_some());
        assert_eq!(started(u32::MAX), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_runtime_dir_is_private() {
        let d = runtime_dir().unwrap();
        owned_private_dir(&d).unwrap();
        // One anyone can write is refused.
        let open = scratch("open");
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(owned_private_dir(&open).is_err());
        std::fs::remove_dir_all(&open).unwrap();
    }
}
