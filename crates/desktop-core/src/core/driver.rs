//! Driver-change awareness. The desktop reads the NVIDIA driver version through NVML when it
//! starts and when the main window opens, and compares it with the version the user last saw
//! (`settings.json`). A different version shows a notice until the user dismisses it, because
//! saved profiles and past results were verified on the earlier driver.

use serde::{Deserialize, Serialize};
use tracing::warn;

use super::AppCore;

/// The NVIDIA driver changed since the user last saw it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverChange {
    pub previous: String,
    pub current: String,
}

/// The notice to show for `known` (last seen) and `current` (read now), if any.
pub fn driver_change(known: Option<&str>, current: Option<&str>) -> Option<DriverChange> {
    match (known, current) {
        (Some(previous), Some(current)) if previous != current => Some(DriverChange {
            previous: previous.to_owned(),
            current: current.to_owned(),
        }),
        _ => None,
    }
}

impl AppCore {
    /// Read the driver version now (blocking NVML call; run it off the UI thread). Demo mode
    /// never reads the real driver.
    pub fn check_driver(&self) {
        if self.mock_mode {
            return;
        }
        let ctx = super::bench::measurement_context(false);
        let version = ctx.driver.clone();
        let mut g = self.state.write().unwrap_or_else(|e| e.into_inner());
        g.current_context = version.as_ref().map(|_| ctx);
        drop(g);
        match version {
            Some(version) => self.note_driver(version),
            None => warn!("couldn't read the NVIDIA driver version"),
        }
        self.emit_state_changed();
    }

    /// Record the driver version read now. The first version ever read becomes the known one
    /// silently, so a fresh install shows no notice.
    pub fn note_driver(&self, current: String) {
        let mut g = self.state.write().unwrap_or_else(|e| e.into_inner());
        let changed_state = g.current_driver.as_deref() != Some(current.as_str());
        g.current_driver = Some(current.clone());
        if g.settings.known_driver.is_none() {
            g.settings.known_driver = Some(current);
            let settings = g.settings.clone();
            drop(g);
            self.persist_settings_logged(&settings);
        } else {
            drop(g);
        }
        if changed_state {
            self.emit_state_changed();
        }
    }

    /// Dismiss the driver-change notice: the current driver becomes the known one.
    pub fn acknowledge_driver(&self) -> Result<(), String> {
        let mut g = self
            .state
            .write()
            .map_err(|_| "state lock poisoned".to_string())?;
        let Some(current) = g.current_driver.clone() else {
            return Ok(());
        };
        let mut settings = g.settings.clone();
        settings.known_driver = Some(current);
        self.persist_settings(&settings)?;
        g.settings = settings;
        drop(g);
        self.emit_state_changed();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_different_known_version_is_a_change() {
        assert_eq!(driver_change(None, Some("621.47")), None);
        assert_eq!(driver_change(Some("621.47"), None), None);
        assert_eq!(driver_change(Some("621.47"), Some("621.47")), None);
        assert_eq!(
            driver_change(Some("621.47"), Some("622.10")),
            Some(DriverChange {
                previous: "621.47".into(),
                current: "622.10".into(),
            })
        );
    }
}
