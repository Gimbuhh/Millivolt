//! User-session storage under `%LOCALAPPDATA%\Millivolt\` (AGENTS.md §3.C, §4.C, §10.B).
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
use millivolt_shared::{AppSettings, OverlayLayout, WsApiFile, built_in_overlay_presets};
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

    pub fn load_settings(&self) -> AppSettings {
        let path = self.settings_path();
        match fs::read_to_string(&path) {
            Ok(raw) => match AppSettings::from_json_str(&raw) {
                Ok(settings) => settings,
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "failed to parse settings.json; using defaults");
                    AppSettings::default()
                }
            },
            Err(_) => AppSettings::default(),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        self.ensure_dirs()?;
        let json = settings
            .to_json_pretty()
            .context("settings validation failed before write")?;
        atomic_write(&self.settings_path(), json.as_bytes())
    }

    /// Load built-in presets merged with any user-saved layout files under `layouts\`.
    pub fn load_layouts(&self) -> Vec<OverlayLayout> {
        let mut layouts = built_in_overlay_presets();
        let dir = self.layouts_dir();
        let Ok(entries) = fs::read_dir(&dir) else {
            return layouts;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            match OverlayLayout::from_json_str(&raw) {
                Ok(layout) => {
                    if let Some(existing) =
                        layouts.iter_mut().find(|l| l.preset_id == layout.preset_id)
                    {
                        *existing = layout;
                    } else {
                        layouts.push(layout);
                    }
                }
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "skipping invalid overlay layout file");
                }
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
        atomic_write(&self.layouts_dir().join(filename), json.as_bytes())
    }

    pub fn delete_layout(&self, preset_id: &str) -> Result<()> {
        let path = self.layouts_dir().join(format!("{preset_id}.json"));
        if path.exists() {
            fs::remove_file(&path)
                .with_context(|| format!("failed removing {}", path.display()))?;
        }
        Ok(())
    }

    /// Atomically publish `api.json` for loopback WebSocket clients (§8.C).
    /// Callers must never log the contents of `api_file.token` (§10.B).
    pub fn write_api_file(&self, api_file: &WsApiFile) -> Result<()> {
        self.ensure_dirs()?;
        let json = serde_json::to_string_pretty(api_file)?;
        atomic_write(&self.api_json_path(), json.as_bytes())
    }

    pub fn remove_api_file(&self) {
        let path = self.api_json_path();
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
    }
}

fn atomic_write(target: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = target.with_extension("json.tmp");
    fs::write(&tmp, bytes).with_context(|| format!("failed writing {}", tmp.display()))?;
    // On Windows, `fs::rename` fails if the destination exists; copy-replace or remove+rename.
    if target.exists() {
        let _ = fs::remove_file(target);
    }
    fs::rename(&tmp, target)
        .with_context(|| format!("failed renaming {} -> {}", tmp.display(), target.display()))?;
    Ok(())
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
            manual_pid: Some(1234),
            ..AppSettings::default()
        };
        paths.save_settings(&settings).unwrap();
        assert_eq!(paths.load_settings().manual_pid, Some(1234));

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
            manual_pid: Some(42),
            ..AppSettings::default()
        };
        mock.save_settings(&settings).unwrap();
        assert_eq!(mock.load_settings().manual_pid, Some(42));
        assert!(!real.settings_path().exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
