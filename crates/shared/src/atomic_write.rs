//! Crash-safe atomic file writer shared across Millivolt crates.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Atomically write `bytes` to `target` by writing a unique sibling temp file and replacing
/// `target` with `fs::rename` (which uses `MOVEFILE_REPLACE_EXISTING` on Windows, so `target` is
/// never removed before the replacement is ready).
///
/// With `sync_file` the content is flushed to disk before the rename, so a power loss leaves the
/// old file or the new one, never an empty or cut-off one. The renamed file is flushed once more
/// to get the rename itself to disk.
pub fn atomic_write_bytes(target: &Path, bytes: &[u8], sync_file: bool) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = unique_tmp_path(target);
    let write_res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        if sync_file {
            f.sync_all()?;
        }
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if sync_file {
        // The new content is safe already. Another program may hold the file for a moment.
        let _ = OpenOptions::new()
            .write(true)
            .open(target)
            .and_then(|f| f.sync_all());
    }
    Ok(())
}

fn unique_tmp_path(target: &Path) -> PathBuf {
    let pid = std::process::id();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut name = target
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "file".into());
    name.push(format!(".{pid}.{seq}.tmp"));
    target.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_existing_file_without_leaving_temp_files() {
        let dir = std::env::temp_dir().join(format!(
            "millivolt-atomic-write-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("state.json");

        atomic_write_bytes(&path, b"first", true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"first");

        atomic_write_bytes(&path, b"second", false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");

        let entries: Vec<_> = fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
