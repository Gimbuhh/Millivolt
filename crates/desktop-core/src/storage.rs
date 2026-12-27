//! User-session storage under `%LOCALAPPDATA%\Millivolt\`.
//!
//! Stores versioned `settings.json`, custom overlay layouts in `layouts\`, ephemeral WS discovery
//! in `api.json`, and rotating user-session logs in `logs\`. Never logs the WS bearer token.
//!
//! Mock mode keeps its settings and layouts in `mock\` so trying the app out never changes the
//! real configuration; `api.json` and `logs\` stay in the main folder (only one instance runs,
//! and the Stream Deck plugin looks for `api.json` there).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use millivolt_shared::{
    AppSettings, FileRecovery, LayoutValidationError, OverlayLayout, ParseError,
    SettingsValidationError, StateFile, StateFileKind, WsApiFile, built_in_overlay_presets,
    note_recovery,
};
use tracing::warn;

#[derive(Clone, Debug)]
pub struct DesktopPaths {
    /// `api.json` and `logs\`.
    pub root: PathBuf,
    /// `settings.json` and `layouts\` (a subfolder of `root` in mock mode).
    pub data: PathBuf,
}

impl DesktopPaths {
    /// Resolve `%LOCALAPPDATA%\Millivolt\`.
    pub fn default_user_dir() -> Self {
        Self::from_root(Self::user_root())
    }

    /// Like [`Self::default_user_dir`], with settings and layouts in `mock\`.
    pub fn mock_user_dir() -> Self {
        Self::from_root(Self::user_root()).with_mock_data()
    }

    pub fn from_root(root: PathBuf) -> Self {
        Self {
            data: root.clone(),
            root,
        }
    }

    fn with_mock_data(mut self) -> Self {
        self.data = self.root.join("mock");
        self
    }

    fn user_root() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Millivolt")
    }

    pub fn settings_path(&self) -> PathBuf {
        self.data.join("settings.json")
    }

    pub fn layouts_dir(&self) -> PathBuf {
        self.data.join("layouts")
    }

    pub fn api_json_path(&self) -> PathBuf {
        self.root.join("api.json")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// The folders with logs: the app's and overlay's, and the service's if it exists.
    pub fn log_folders(&self) -> Vec<PathBuf> {
        let service = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
            .join("Millivolt")
            .join("logs");
        std::iter::once(self.logs_dir())
            .chain(service.is_dir().then_some(service))
            .collect()
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(&self.root)
            .with_context(|| format!("failed creating {}", self.root.display()))?;
        // `layouts\` is inside `data`, so this creates the mock folder too.
        fs::create_dir_all(self.layouts_dir())
            .with_context(|| format!("failed creating {}", self.layouts_dir().display()))?;
        fs::create_dir_all(self.logs_dir())
            .with_context(|| format!("failed creating {}", self.logs_dir().display()))?;
        Ok(())
    }

    fn settings_file(&self) -> StateFile<AppSettings> {
        StateFile::new(self.settings_path(), |raw| {
            AppSettings::from_json_str(utf8(raw)?).map_err(|e| match e {
                SettingsValidationError::UnsupportedSchemaVersion { .. } => {
                    ParseError::Newer(e.to_string())
                }
                _ => ParseError::from_message(e.to_string()),
            })
        })
    }

    fn layout_file(&self, path: PathBuf) -> StateFile<OverlayLayout> {
        StateFile::new(path, |raw| {
            OverlayLayout::from_json_str(utf8(raw)?).map_err(|e| match e {
                LayoutValidationError::UnsupportedSchemaVersion { .. } => {
                    ParseError::Newer(e.to_string())
                }
                _ => ParseError::from_message(e.to_string()),
            })
        })
    }

    /// The saved settings, or the defaults when there are none. Settings that had to be restored
    /// or are lost are noted for the user ([`Self::file_recovery`]).
    pub fn load_settings(&self) -> AppSettings {
        let (settings, recovery) = self
            .settings_file()
            .load()
            .split(StateFileKind::AppSettings);
        self.note_file_recovery(recovery);
        settings.unwrap_or_default()
    }

    /// Files that were restored or lost, until the user dismisses it. A file of its own, because
    /// an older Millivolt refuses settings with a field it doesn't know.
    fn recovery_path(&self) -> PathBuf {
        self.data.join("file-recovery.json")
    }

    pub fn file_recovery(&self) -> Vec<FileRecovery> {
        fs::read(self.recovery_path())
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    pub fn note_file_recovery(&self, new: Option<FileRecovery>) {
        let Some(new) = new else {
            return;
        };
        let mut list = self.file_recovery();
        note_recovery(&mut list, new);
        let saved = serde_json::to_vec_pretty(&list)
            .map_err(anyhow::Error::from)
            .and_then(|json| atomic_write(&self.recovery_path(), &json));
        if let Err(e) = saved {
            warn!(error = %e, "couldn't save what was recovered");
        }
    }

    pub fn dismiss_file_recovery(&self) -> Result<()> {
        match fs::remove_file(self.recovery_path()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        self.ensure_dirs()?;
        let json = settings
            .to_json_pretty()
            .context("settings validation failed before write")?;
        self.settings_file()
            .save(json.as_bytes())
            .context("failed saving settings.json")
    }

    /// Load built-in presets merged with any user-saved layout files under `layouts\`.
    pub fn load_layouts(&self) -> Vec<OverlayLayout> {
        let mut layouts = built_in_overlay_presets();
        let dir = self.layouts_dir();
        let Ok(entries) = fs::read_dir(&dir) else {
            return layouts;
        };

        // Loading can add and rename files, so the list comes first.
        let files: std::collections::BTreeSet<PathBuf> = entries
            .flatten()
            .map(|e| {
                let mut path = e.path();
                if path.extension().is_some_and(|ext| ext == "last-good") {
                    path.set_extension("");
                }
                path
            })
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        for path in files {
            let (layout, recovery) = self
                .layout_file(path)
                .load()
                .split(StateFileKind::OverlayLayout);
            self.note_file_recovery(recovery);
            let Some(layout) = layout else {
                continue;
            };
            if let Some(existing) = layouts.iter_mut().find(|l| l.preset_id == layout.preset_id) {
                *existing = layout;
            } else {
                layouts.push(layout);
            }
        }
        layouts
    }

    pub fn save_layout(&self, layout: &OverlayLayout) -> Result<()> {
        self.ensure_dirs()?;
        let json = layout
            .to_json_pretty()
            .context("layout validation failed before write")?;
        let filename = format!("{}.json", layout.preset_id);
        self.layout_file(self.layouts_dir().join(filename))
            .save(json.as_bytes())
            .context("failed saving the overlay layout")
    }

    pub fn delete_layout(&self, preset_id: &str) -> Result<()> {
        let path = self.layouts_dir().join(format!("{preset_id}.json"));
        self.layout_file(path)
            .remove()
            .context("failed removing the overlay layout")
    }

    /// Atomically publish `api.json` for loopback WebSocket clients.
    /// Callers must never log the contents of `api_file.token`.
    pub fn write_api_file(&self, api_file: &WsApiFile) -> Result<()> {
        self.ensure_dirs()?;
        let json = serde_json::to_string_pretty(api_file)?;
        // Written again at every start, so it isn't flushed and has no copy.
        let path = self.api_json_path();
        millivolt_shared::atomic_write_bytes(&path, json.as_bytes(), false)
            .with_context(|| format!("failed atomically writing {}", path.display()))
    }

    pub fn remove_api_file(&self) {
        let path = self.api_json_path();
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
    }
}

fn utf8(raw: &[u8]) -> Result<&str, ParseError> {
    std::str::from_utf8(raw).map_err(|e| ParseError::Damaged(e.to_string()))
}

/// Replaces `target` and flushes it to disk.
pub(crate) fn atomic_write(target: &Path, bytes: &[u8]) -> Result<()> {
    millivolt_shared::atomic_write_bytes(target, bytes, true)
        .with_context(|| format!("failed atomically writing {}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{OverlayAnchor, PRESET_CLASSIC_COMPACT_ID};

    #[test]
    fn round_trips_settings_layouts_and_api_file() {
        let dir = std::env::temp_dir().join(format!(
            "millivolt-desktop-storage-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let paths = DesktopPaths::from_root(dir.clone());

        let settings = AppSettings {
            tuning_only: true,
            manual_pid: Some(1234),
            ..AppSettings::default()
        };
        paths.save_settings(&settings).unwrap();
        let loaded_settings = paths.load_settings();
        assert!(loaded_settings.tuning_only);
        assert_eq!(
            loaded_settings.manual_pid, None,
            "manual_pid is transient and must not persist across restarts"
        );

        let mut layout = OverlayLayout::classic_compact();
        layout.anchor = OverlayAnchor::BottomRight;
        paths.save_layout(&layout).unwrap();
        let loaded = paths.load_layouts();
        let classic = loaded
            .iter()
            .find(|l| l.preset_id == PRESET_CLASSIC_COMPACT_ID)
            .unwrap();
        assert_eq!(classic.anchor, OverlayAnchor::BottomRight);

        let api = WsApiFile {
            port: 54321,
            token: "0".repeat(64),
            pid: 99,
            protocol_version: 1,
        };
        paths.write_api_file(&api).unwrap();
        assert!(paths.api_json_path().is_file());
        paths.remove_api_file();
        assert!(!paths.api_json_path().exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_settings_file_is_never_overwritten() {
        let profile = millivolt_shared::TuningProfile {
            id: millivolt_shared::ProfileId::new("mine").unwrap(),
            name: "Mine".into(),
            description: String::new(),
            gpu: millivolt_shared::GpuSelector::Index(0),
            curve: millivolt_shared::CurveSpec::Custom {
                max_mv: 900,
                mhz_at_max: None,
            },
            memory: millivolt_shared::MemorySpec::Stock,
        };
        for how in ["empty", "zeros", "cut off"] {
            let dir = std::env::temp_dir().join(format!(
                "millivolt-damaged-settings-{}-{}",
                how.replace(' ', "-"),
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            let paths = DesktopPaths::from_root(dir.clone());
            let settings = AppSettings {
                custom_profiles: vec![profile.clone()],
                ..AppSettings::default()
            };
            paths.save_settings(&settings).unwrap();
            let good = fs::read(paths.settings_path()).unwrap();
            let bad = match how {
                "empty" => Vec::new(),
                "zeros" => vec![0; good.len()],
                _ => good[..good.len() / 2].to_vec(),
            };
            fs::write(paths.settings_path(), &bad).unwrap();

            // What the app does: start, then save on the first change.
            let loaded = paths.load_settings();
            paths.save_settings(&loaded).unwrap();
            let kept = fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .any(|e| e.path().is_file() && fs::read(e.path()).unwrap() == bad);
            assert!(kept, "{how}: the damaged file was overwritten");
            assert_eq!(
                loaded.custom_profiles,
                std::slice::from_ref(&profile),
                "{how}"
            );
            let noted = paths.file_recovery();
            assert_eq!(noted.len(), 1, "{how}");
            assert!(noted[0].restored, "{how}");
            assert_eq!(noted[0].kept_as.as_deref(), Some("settings.json.damaged-1"));
            paths.dismiss_file_recovery().unwrap();
            assert!(paths.file_recovery().is_empty());
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn settings_from_a_newer_version_are_kept_and_reported_as_lost() {
        let dir =
            std::env::temp_dir().join(format!("millivolt-newer-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let paths = DesktopPaths::from_root(dir.clone());
        paths.ensure_dirs().unwrap();
        // The same schema with a field this version doesn't know, and a newer schema.
        for (n, newer) in [
            r#"{"schema_version":1,"new_setting":true}"#,
            r#"{"schema_version":2}"#,
        ]
        .into_iter()
        .enumerate()
        {
            fs::write(paths.settings_path(), newer).unwrap();
            let _ = fs::remove_file(dir.join("settings.json.last-good"));
            assert_eq!(paths.load_settings(), AppSettings::default());
            paths.save_settings(&AppSettings::default()).unwrap();
            let name = format!("settings.json.newer-version-{}", n + 1);
            assert_eq!(fs::read_to_string(dir.join(&name)).unwrap(), newer);
            let noted = paths.file_recovery();
            assert_eq!(noted[0].problem, millivolt_shared::FileProblem::Newer);
            assert!(!noted[0].restored);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_layout_is_restored_and_a_deleted_one_stays_deleted() {
        let dir =
            std::env::temp_dir().join(format!("millivolt-damaged-layout-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let paths = DesktopPaths::from_root(dir.clone());
        let mut layout = OverlayLayout::classic_compact();
        layout.anchor = OverlayAnchor::BottomRight;
        paths.save_layout(&layout).unwrap();
        let file = paths
            .layouts_dir()
            .join(format!("{}.json", layout.preset_id));
        fs::write(&file, []).unwrap();
        let anchor = |p: &DesktopPaths| {
            p.load_layouts()
                .into_iter()
                .find(|l| l.preset_id == PRESET_CLASSIC_COMPACT_ID)
                .unwrap()
                .anchor
        };
        assert_eq!(anchor(&paths), OverlayAnchor::BottomRight);
        assert_eq!(paths.file_recovery()[0].file, StateFileKind::OverlayLayout);
        fs::remove_file(&file).unwrap();
        assert_eq!(anchor(&paths), OverlayAnchor::BottomRight);
        paths.delete_layout(&layout.preset_id).unwrap();
        assert_ne!(anchor(&paths), OverlayAnchor::BottomRight);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mock_mode_keeps_settings_apart_but_shares_api_file_and_logs() {
        let dir = std::env::temp_dir().join(format!(
            "millivolt-desktop-mock-paths-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let real = DesktopPaths::from_root(dir.clone());
        let mock = DesktopPaths::from_root(dir.clone()).with_mock_data();

        assert_eq!(mock.settings_path(), dir.join("mock").join("settings.json"));
        assert_eq!(mock.layouts_dir(), dir.join("mock").join("layouts"));
        assert_eq!(mock.api_json_path(), real.api_json_path());
        assert_eq!(mock.logs_dir(), real.logs_dir());

        let settings = AppSettings {
            tuning_only: true,
            ..AppSettings::default()
        };
        mock.save_settings(&settings).unwrap();
        assert!(mock.load_settings().tuning_only);
        assert!(!real.settings_path().exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
