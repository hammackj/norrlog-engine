//! Saving hand-made settings: atomically, and saying so when it fails.
//!
//! The settings are corrections nothing can regenerate (buff and actor
//! marks, classes, task and Sky definitions, ticks), so a failed save must
//! leave the last good file where it was. Each write goes to a temporary
//! file of its own beside the target, is flushed to disk, and is renamed
//! over the target only once it is complete.
//!
//! The settings are private (they name the characters played with), so on
//! Unix every file is written owner-only, 0600, whatever the umask: the
//! temporary is created that way, and the rename makes it the file. A file
//! someone opened up to more than its owner is closed again by the next
//! save. Elsewhere a new file takes the directory's access rules, as any
//! file made there would.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Makes each temporary name unique within the process; the process id
/// makes it unique across processes sharing the directory.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Change the settings file at `path` as one step that no other update of
/// it, from this process or another, can come between: read what the file
/// holds now (`absent()` when there is no file yet), apply `edit`, and
/// write the result back, all while holding a lock on a sibling lock file
/// that the rename never replaces. Returns what was written.
///
/// Every engine sharing a settings directory edits the file as it stands,
/// not its own copy from when it started, so one engine's save cannot
/// discard another's. A file that is there but cannot be read or parsed is
/// an error, and is left as it is.
pub(crate) fn update<T>(
    path: &Path,
    absent: impl FnOnce() -> T,
    edit: impl FnOnce(&mut T),
) -> anyhow::Result<T>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
{
    use anyhow::Context as _;
    let _held = lock(path).with_context(|| format!("locking {}", path.display()))?;
    let mut value =
        match read_optional(path).with_context(|| format!("reading {}", path.display()))? {
            None => absent(),
            Some(t) => serde_json::from_str(&t).map_err(|e| {
                anyhow::anyhow!("{} is not valid ({e}); it is left as it is", path.display())
            })?,
        };
    edit(&mut value);
    let json = serde_json::to_string_pretty(&value)?;
    write_atomic(path, json.as_bytes()).with_context(|| format!("saving {}", path.display()))?;
    Ok(value)
}

/// An exclusive lock for updating `path`, held until the file returned is
/// dropped. Taken on `.<name>.lock` beside it rather than on the file
/// itself, which each save replaces with a new one.
fn lock(path: &Path) -> std::io::Result<std::fs::File> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let f = private_options()
        .create(true)
        .truncate(false)
        .open(dir.join(format!(".{name}.lock")))?;
    f.lock()?;
    Ok(f)
}

/// Replace `path` with `bytes`, or leave it as it was and say why.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut f = private_options().create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Options for writing a settings file: owner-only on Unix.
pub(crate) fn private_options() -> std::fs::OpenOptions {
    let mut o = std::fs::OpenOptions::new();
    o.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        o.mode(0o600);
    }
    o
}

/// A settings file's text; `None` when there is no such file yet. Any other
/// failure is an error, so a file that is there but unreadable is never
/// mistaken for an empty one and written over.
pub(crate) fn read_optional(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "norrlog-settings-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_write_replaces_the_file_and_leaves_no_temporary() {
        let d = dir();
        let p = d.join("marks.json");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "two");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_failed_write_keeps_the_last_good_file() {
        let d = dir();
        let p = d.join("marks.json");
        write_atomic(&p, b"good").unwrap();
        // The rename cannot replace a directory: the write fails late,
        // after the temporary was written in full.
        let blocked = d.join("blocked.json");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("x"), b"").unwrap();
        assert!(write_atomic(&blocked, b"new").is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "good");
        let left: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(left.is_empty(), "the temporary is removed");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Whatever the umask, a save leaves the file owner-only: a new one,
    /// and one that was already 0600 (the rename installs the temporary's
    /// inode, so its mode is what the file ends up with).
    #[cfg(unix)]
    #[test]
    fn a_saved_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let d = dir();
        let fresh = d.join("fresh.json");
        write_atomic(&fresh, b"one").unwrap();
        assert_eq!(mode(&fresh), 0o600, "a new file");

        let kept = d.join("kept.json");
        std::fs::write(&kept, b"one").unwrap();
        std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic(&kept, b"two").unwrap();
        assert_eq!(mode(&kept), 0o600, "an existing private file");

        let opened = d.join("opened.json");
        std::fs::write(&opened, b"one").unwrap();
        std::fs::set_permissions(&opened, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_atomic(&opened, b"two").unwrap();
        assert_eq!(mode(&opened), 0o600, "closed again");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn missing_is_none_and_unreadable_is_an_error() {
        let d = dir();
        assert_eq!(read_optional(&d.join("none.json")).unwrap(), None);
        assert!(read_optional(&d).is_err(), "a directory is not a file");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
