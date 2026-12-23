//! Settings and state files that survive a hard freeze or power loss.
//!
//! [`StateFile`] flushes every save to disk, keeps a second copy (`<name>.last-good`) and never
//! overwrites a file it can't read: that one is renamed to `<name>.damaged-1` (or
//! `<name>.newer-version-1` when a newer Millivolt wrote it).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::atomic_write_bytes;

/// Why a file couldn't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileProblem {
    /// The file is gone, but its copy is still there.
    Missing,
    Damaged,
    /// Written by a newer Millivolt version.
    Newer,
}

/// What a recovered file holds, as the user knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateFileKind {
    /// The app's `settings.json`: custom profiles, favorites and every other app setting.
    AppSettings,
    OverlayLayout,
    /// `track-record.json`.
    GamingHours,
    /// The service's `daily.json`.
    EverydayProfile,
    /// The service's `journal.json`.
    CrashHistory,
    /// The service's `reference-curve.gpu0.json`.
    StockCurve,
    /// The Component Manager's `settings.json` (**Install vetted updates automatically**).
    UpdateSettings,
}

/// One file that was restored from its copy or lost, shown in the app until it is dismissed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecovery {
    pub file: StateFileKind,
    pub problem: FileProblem,
    /// Restored from the copy. Otherwise its content is lost and starts over.
    pub restored: bool,
    /// Name of the unreadable file, kept in the same folder.
    #[serde(default)]
    pub kept_as: Option<String>,
}

/// Adds `new`, replacing an earlier entry for the same file. A loss stays a loss: what a later
/// copy restores is only what was saved after it.
pub fn note_recovery(list: &mut Vec<FileRecovery>, mut new: FileRecovery) {
    if new.file != StateFileKind::OverlayLayout
        && let Some(i) = list.iter().position(|r| r.file == new.file)
    {
        let old = list.remove(i);
        if new.restored && !old.restored {
            new = old;
        }
    }
    list.push(new);
}

/// Why the bytes of a file couldn't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    Damaged(String),
    Newer(String),
}

impl ParseError {
    /// Sorts a JSON error. Millivolt writes these files itself, so a field or value it doesn't
    /// know comes from a newer version: damage doesn't add valid JSON.
    pub fn from_message(message: String) -> Self {
        if message.contains("unknown field `") || message.contains("unknown variant `") {
            Self::Newer(message)
        } else {
            Self::Damaged(message)
        }
    }

    fn problem(&self) -> FileProblem {
        match self {
            Self::Damaged(_) => FileProblem::Damaged,
            Self::Newer(_) => FileProblem::Newer,
        }
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Damaged(m) | Self::Newer(m) => f.write_str(m),
        }
    }
}

/// Parses JSON whose `schema_version`, when it has one, must be `supported`.
pub fn parse_versioned<T: DeserializeOwned>(raw: &[u8], supported: u32) -> Result<T, ParseError> {
    let value: serde_json::Value =
        serde_json::from_slice(raw).map_err(|e| ParseError::Damaged(e.to_string()))?;
    if let Some(version) = value.get("schema_version") {
        match version.as_u64() {
            Some(v) if v == u64::from(supported) => {}
            Some(v) if v > u64::from(supported) => {
                return Err(ParseError::Newer(format!(
                    "schema_version {v} is newer than {supported}"
                )));
            }
            _ => {
                return Err(ParseError::Damaged(format!(
                    "unsupported schema_version {version} (expected {supported})"
                )));
            }
        }
    }
    serde_json::from_value(value).map_err(|e| ParseError::from_message(e.to_string()))
}

/// The file that couldn't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLoss {
    pub problem: FileProblem,
    pub kept_as: Option<String>,
}

impl FileLoss {
    pub fn report(self, file: StateFileKind, restored: bool) -> FileRecovery {
        FileRecovery {
            file,
            problem: self.problem,
            restored,
            kept_as: self.kept_as,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Loaded<T> {
    /// Never saved.
    Missing,
    Current(T),
    /// Read from the copy, which is the current file again.
    Restored(T, FileLoss),
    /// Neither the file nor its copy could be read.
    Lost(FileLoss),
}

impl<T> Loaded<T> {
    /// The content, wherever it came from.
    pub fn into_value(self) -> Option<T> {
        match self {
            Self::Current(v) | Self::Restored(v, _) => Some(v),
            Self::Missing | Self::Lost(_) => None,
        }
    }

    /// The content, and what to tell the user about it.
    pub fn split(self, file: StateFileKind) -> (Option<T>, Option<FileRecovery>) {
        match self {
            Self::Missing => (None, None),
            Self::Current(v) => (Some(v), None),
            Self::Restored(v, loss) => (Some(v), Some(loss.report(file, true))),
            Self::Lost(loss) => (None, Some(loss.report(file, false))),
        }
    }
}

/// One settings or state file and its copy.
pub struct StateFile<T> {
    path: PathBuf,
    parse: fn(&[u8]) -> Result<T, ParseError>,
    copy: bool,
}

impl<T> StateFile<T> {
    pub fn new(path: impl Into<PathBuf>, parse: fn(&[u8]) -> Result<T, ParseError>) -> Self {
        Self {
            path: path.into(),
            parse,
            copy: true,
        }
    }

    /// For a file whose older content would be wrong to use.
    pub fn without_copy(mut self) -> Self {
        self.copy = false;
        self
    }

    fn copy_path(&self) -> PathBuf {
        with_suffix(&self.path, ".last-good")
    }

    /// Reads the file, or its copy when the file can't be used.
    pub fn load(&self) -> Loaded<T> {
        let (problem, raw) = match read(&self.path) {
            Ok(None) => (FileProblem::Missing, None),
            Ok(Some(raw)) => match (self.parse)(&raw) {
                Ok(value) => {
                    self.refresh_copy(&raw);
                    return Loaded::Current(value);
                }
                Err(e) => {
                    warn!(path = %self.path.display(), error = %e, "can't use this file");
                    (e.problem(), Some(raw))
                }
            },
            Err(e) => {
                warn!(path = %self.path.display(), error = %e, "can't read this file");
                (FileProblem::Damaged, None)
            }
        };
        let mut loss = FileLoss {
            problem,
            kept_as: None,
        };
        if problem != FileProblem::Missing {
            match set_aside(&self.path, problem) {
                Ok(name) => loss.kept_as = Some(name),
                // It stays where it is, and `save` refuses to replace it.
                Err(e) => {
                    warn!(path = %self.path.display(), error = %e, "couldn't set the file aside");
                }
            }
        }
        if !self.copy {
            return if problem == FileProblem::Missing {
                Loaded::Missing
            } else {
                Loaded::Lost(loss)
            };
        }

        let copy = self.copy_path();
        match read(&copy) {
            Ok(Some(good)) => match (self.parse)(&good) {
                Ok(value) => {
                    if !self.path.exists()
                        && let Err(e) = atomic_write_bytes(&self.path, &good, true)
                    {
                        warn!(path = %self.path.display(), error = %e, "couldn't put the copy back");
                    }
                    warn!(path = %self.path.display(), "restored from its copy");
                    return Loaded::Restored(value, loss);
                }
                Err(e) => {
                    warn!(path = %copy.display(), error = %e, "can't use the copy either");
                    if raw.as_ref() == Some(&good) && loss.kept_as.is_some() {
                        let _ = fs::remove_file(&copy);
                    } else {
                        let kept = set_aside(&copy, e.problem()).ok();
                        if problem == FileProblem::Missing {
                            loss = FileLoss {
                                problem: e.problem(),
                                kept_as: kept,
                            };
                        }
                    }
                }
            },
            Ok(None) if problem == FileProblem::Missing => return Loaded::Missing,
            Ok(None) => {}
            Err(e) => warn!(path = %copy.display(), error = %e, "can't read the copy either"),
        }
        Loaded::Lost(loss)
    }

    /// Saves `bytes` to the file, then to its copy, each flushed to disk. After a freeze at any
    /// moment, at least one of the two is complete. A file that can't be read is set aside first,
    /// and nothing is written when that fails.
    pub fn save(&self, bytes: &[u8]) -> io::Result<()> {
        if let Some(raw) = read(&self.path)? {
            if let Err(e) = (self.parse)(&raw) {
                warn!(path = %self.path.display(), error = %e, "can't use the file being replaced; keeping it");
                set_aside(&self.path, e.problem())?;
            } else if raw == bytes {
                self.refresh_copy(bytes);
                return Ok(());
            }
        }
        atomic_write_bytes(&self.path, bytes, true)?;
        self.refresh_copy(bytes);
        Ok(())
    }

    /// Removes the file and its copy (not the files kept aside).
    pub fn remove(&self) -> io::Result<()> {
        // The copy goes first: alone, it would bring the file back.
        for path in [self.copy_path(), self.path.clone()] {
            match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    /// The file is good, so a problem with the copy is only logged.
    fn refresh_copy(&self, good: &[u8]) {
        if !self.copy {
            return;
        }
        let copy = self.copy_path();
        if fs::read(&copy).is_ok_and(|c| c == good) {
            return;
        }
        if let Err(e) = atomic_write_bytes(&copy, good, true) {
            warn!(path = %copy.display(), error = %e, "couldn't save the copy");
        }
    }
}

/// `Ok(None)` when the file doesn't exist. Another program (a virus scanner) can hold a file for a
/// moment, so a failed read is tried again.
fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut tries = 0;
    loop {
        match fs::read(path) {
            Ok(raw) => return Ok(Some(raw)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) if tries == 3 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// Renames an unreadable file to the first free `<name>.damaged-N` or `<name>.newer-version-N`.
fn set_aside(path: &Path, problem: FileProblem) -> io::Result<String> {
    let label = match problem {
        FileProblem::Newer => "newer-version",
        FileProblem::Damaged | FileProblem::Missing => "damaged",
    };
    for n in 1..10_000 {
        let kept = with_suffix(path, &format!(".{label}-{n}"));
        if fs::symlink_metadata(&kept).is_ok() {
            continue;
        }
        fs::rename(path, &kept)?;
        let name = kept.file_name().unwrap_or_default().to_string_lossy();
        warn!(path = %path.display(), kept_as = %name, "kept the unreadable file");
        return Ok(name.into_owned());
    }
    Err(io::Error::other("too many files kept aside"))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    struct Doc {
        schema_version: u32,
        value: u32,
    }

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "mv-state-file-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self) -> StateFile<Doc> {
            StateFile::new(self.0.join("doc.json"), |raw| parse_versioned(raw, 1))
        }

        fn put(&self, name: &str, bytes: &[u8]) {
            fs::write(self.0.join(name), bytes).unwrap();
        }

        fn get(&self, name: &str) -> Option<Vec<u8>> {
            fs::read(self.0.join(name)).ok()
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn json(value: u32) -> Vec<u8> {
        serde_json::to_vec(&Doc {
            schema_version: 1,
            value,
        })
        .unwrap()
    }

    fn doc(value: u32) -> Doc {
        Doc {
            schema_version: 1,
            value,
        }
    }

    #[test]
    fn a_damaged_file_is_restored_from_its_copy_and_kept() {
        let good = json(7);
        for bad in [Vec::new(), vec![0; good.len()], good[..9].to_vec()] {
            let dir = Dir::new();
            dir.file().save(&good).unwrap();
            dir.put("doc.json", &bad);
            let Loaded::Restored(value, loss) = dir.file().load() else {
                panic!("not restored");
            };
            assert_eq!(value, doc(7));
            assert_eq!(loss.problem, FileProblem::Damaged);
            assert_eq!(loss.kept_as.as_deref(), Some("doc.json.damaged-1"));
            assert_eq!(dir.get("doc.json.damaged-1").unwrap(), bad);
            // Repaired: the next start is an ordinary one.
            assert_eq!(dir.file().load(), Loaded::Current(doc(7)));
        }
    }

    #[test]
    fn both_unreadable_files_are_kept_and_nothing_is_made_up() {
        let dir = Dir::new();
        dir.put("doc.json", b"");
        dir.put("doc.json.last-good", b"{\"sch");
        let Loaded::Lost(loss) = dir.file().load() else {
            panic!("not lost");
        };
        assert_eq!(loss.kept_as.as_deref(), Some("doc.json.damaged-1"));
        dir.file().save(&json(1)).unwrap();
        assert_eq!(dir.get("doc.json.damaged-1").unwrap(), b"");
        assert_eq!(dir.get("doc.json.last-good.damaged-1").unwrap(), b"{\"sch");
        assert_eq!(dir.file().load(), Loaded::Current(doc(1)));
    }

    #[test]
    fn a_file_from_a_newer_version_is_never_overwritten() {
        for newer in [
            br#"{"schema_version":2,"value":"new"}"#.to_vec(),
            br#"{"schema_version":2}"#.to_vec(),
        ] {
            let dir = Dir::new();
            // The newer version keeps a copy too, with the same content.
            dir.put("doc.json", &newer);
            dir.put("doc.json.last-good", &newer);
            let Loaded::Lost(loss) = dir.file().load() else {
                panic!("not lost");
            };
            assert_eq!(loss.problem, FileProblem::Newer);
            assert_eq!(dir.names(), ["doc.json.newer-version-1"]);
            dir.file().save(&json(1)).unwrap();
            assert_eq!(dir.get("doc.json.newer-version-1").unwrap(), newer);
        }
        let unknown = ParseError::from_message("unknown field `x`, expected `y`".into());
        assert!(matches!(unknown, ParseError::Newer(_)));
    }

    #[test]
    fn saving_never_replaces_an_unreadable_file() {
        let dir = Dir::new();
        dir.put("doc.json", b"broken 1");
        dir.file().save(&json(1)).unwrap();
        dir.put("doc.json", b"broken 2");
        dir.file().save(&json(2)).unwrap();
        assert_eq!(dir.get("doc.json.damaged-1").unwrap(), b"broken 1");
        assert_eq!(dir.get("doc.json.damaged-2").unwrap(), b"broken 2");
        assert_eq!(dir.file().load(), Loaded::Current(doc(2)));
    }

    #[test]
    fn the_copy_appears_on_the_first_start_after_an_upgrade() {
        let dir = Dir::new();
        dir.put("doc.json", &json(3));
        assert_eq!(dir.file().load(), Loaded::Current(doc(3)));
        assert_eq!(dir.get("doc.json.last-good").unwrap(), json(3));
        // A good file wins over an older or damaged copy.
        dir.put("doc.json.last-good", b"");
        assert_eq!(dir.file().load(), Loaded::Current(doc(3)));
        assert_eq!(dir.names(), ["doc.json", "doc.json.last-good"]);
    }

    #[test]
    fn a_missing_file_comes_back_until_it_is_removed_on_purpose() {
        let dir = Dir::new();
        assert_eq!(dir.file().load(), Loaded::Missing);
        dir.file().save(&json(4)).unwrap();
        fs::remove_file(dir.0.join("doc.json")).unwrap();
        assert!(matches!(
            dir.file().load(),
            Loaded::Restored(
                Doc { value: 4, .. },
                FileLoss {
                    problem: FileProblem::Missing,
                    kept_as: None
                }
            )
        ));
        dir.file().remove().unwrap();
        assert_eq!(dir.file().load(), Loaded::Missing);
        assert!(dir.names().is_empty());
    }

    #[test]
    fn without_a_copy_older_content_is_never_used() {
        let dir = Dir::new();
        let file = || dir.file().without_copy();
        file().save(&json(5)).unwrap();
        assert_eq!(dir.names(), ["doc.json"]);
        dir.put("doc.json", b"");
        assert!(matches!(file().load(), Loaded::Lost(_)));
        assert_eq!(dir.names(), ["doc.json.damaged-1"]);
    }

    #[test]
    fn a_loss_stays_reported_as_a_loss() {
        let entry = |restored| FileRecovery {
            file: StateFileKind::AppSettings,
            problem: FileProblem::Damaged,
            restored,
            kept_as: None,
        };
        let mut list = vec![entry(false)];
        note_recovery(&mut list, entry(true));
        assert_eq!(list, [entry(false)]);
        let mut list = vec![entry(true)];
        note_recovery(&mut list, entry(false));
        assert_eq!(list, [entry(false)]);
    }
}
