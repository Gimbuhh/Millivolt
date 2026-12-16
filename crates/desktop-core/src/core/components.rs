//! Components & Updates actions on [`AppCore`].
//!
//! `hw-service` owns downloads, verification and installs. The desktop only asks for typed
//! operations, mirrors progress from the ~1 Hz `GetState` poll, pauses its PresentMon client
//! while the PresentMon Service is replaced, and hands a service-verified Millivolt installer to
//! UAC (the desktop itself never runs elevated).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::thread;

use millivolt_shared::{
    ComponentActivity, ComponentId, ComponentOperation, ComponentsOverview, ServiceError,
    ServiceRequest, ServiceResponse,
};
use sha2::{Digest, Sha256};
use tracing::{info, warn};

use super::{AppCore, CoreEvent, HubControl};

/// What the UI should do after [`AppCore::launch_staged_app_installer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppInstallerLaunch {
    /// The elevated installer is starting; the app should quit so files can be replaced.
    Started,
    /// Mock mode: nothing was launched.
    Simulated,
}

impl AppCore {
    /// Latest Component Manager overview (refreshed on demand and when an operation ends).
    pub fn component_overview(&self) -> Option<ComponentsOverview> {
        self.state.read().ok().and_then(|g| g.components.clone())
    }

    /// Fetch `GetComponentStatuses` and cache it.
    pub fn refresh_components(&self) -> Result<ComponentsOverview, ServiceError> {
        let result = match self.service.send(ServiceRequest::GetComponentStatuses) {
            Ok(ServiceResponse::ComponentStatuses { overview }) => Ok(*overview),
            Ok(ServiceResponse::Error { error }) => Err(error),
            Ok(other) => Err(ServiceError::Internal {
                message: format!("unexpected response: {other:?}"),
            }),
            Err(e) => Err(e),
        };
        self.store_components(&result);
        result
    }

    pub fn install_component(&self, id: ComponentId) -> Result<ComponentsOverview, ServiceError> {
        self.start_component_operation(ServiceRequest::InstallComponent { component: id }, Some(id))
    }

    pub fn rollback_component(&self, id: ComponentId) -> Result<ComponentsOverview, ServiceError> {
        self.start_component_operation(
            ServiceRequest::RollbackComponent { component: id },
            Some(id),
        )
    }

    /// Uninstall an optional component (PawnIO driver or modules, PresentMon). The PresentMon
    /// client is paused first, like for an install.
    pub fn remove_component(&self, id: ComponentId) -> Result<ComponentsOverview, ServiceError> {
        self.start_component_operation(ServiceRequest::RemoveComponent { component: id }, Some(id))
    }

    /// **Install PawnIO CPU sensors**: the PawnIO driver (when missing or not working), then the
    /// modules, as one service operation.
    pub fn install_cpu_sensors(&self) -> Result<ComponentsOverview, ServiceError> {
        self.start_component_operation(
            ServiceRequest::InstallCpuSensors {},
            Some(ComponentId::PawnIoDriver),
        )
    }

    pub fn refresh_component_manifest(&self) -> Result<ComponentsOverview, ServiceError> {
        self.start_component_operation(ServiceRequest::RefreshComponentManifest, None)
    }

    fn start_component_operation(
        &self,
        request: ServiceRequest,
        component: Option<ComponentId>,
    ) -> Result<ComponentsOverview, ServiceError> {
        // Release PresentMonAPI2.dll before the service starts replacing it.
        if component == Some(ComponentId::PresentMonService) {
            self.set_presentmon_paused(true);
        }
        let result = match self.service.send(request) {
            Ok(ServiceResponse::ComponentOperationStarted { overview }) => Ok(*overview),
            Ok(ServiceResponse::Error { error }) => Err(error),
            Ok(other) => Err(ServiceError::Internal {
                message: format!("unexpected response: {other:?}"),
            }),
            Err(e) => Err(e),
        };
        if let Ok(ov) = &result {
            self.sync_component_activity(ov.activity.as_ref());
        } else if component == Some(ComponentId::PresentMonService) {
            self.set_presentmon_paused(false);
        }
        self.store_components(&result);
        result
    }

    fn store_components(&self, result: &Result<ComponentsOverview, ServiceError>) {
        if let Ok(mut g) = self.state.write() {
            match result {
                Ok(ov) => {
                    g.components = Some(ov.clone());
                    g.components_error = None;
                }
                Err(e) => g.components_error = Some(e.to_string()),
            }
        }
        let _ = self.events_tx.send(CoreEvent::ComponentsChanged);
    }

    /// Called from the `GetState` poll with the service's current operation (if any).
    pub(super) fn on_component_activity(&self, activity: Option<&ComponentActivity>) {
        let (previous, overview_known) = match self.state.read() {
            Ok(g) => (
                g.components.as_ref().and_then(|c| c.activity.clone()),
                g.components.is_some(),
            ),
            Err(_) => return,
        };
        if previous.as_ref() == activity {
            return;
        }
        self.sync_component_activity(activity);
        if activity.is_none() && (previous.is_some() || !overview_known) {
            // An operation just finished: pick up the outcome and the new versions.
            let _ = self.refresh_components();
        } else {
            if let Ok(mut g) = self.state.write()
                && let Some(c) = g.components.as_mut()
            {
                c.activity = activity.cloned();
            }
            let _ = self.events_tx.send(CoreEvent::ComponentsChanged);
        }
    }

    fn sync_component_activity(&self, activity: Option<&ComponentActivity>) {
        let presentmon_op = activity.is_some_and(|a| {
            a.component == Some(ComponentId::PresentMonService)
                && a.operation != ComponentOperation::RefreshManifest
        });
        self.set_presentmon_paused(presentmon_op);
    }

    fn set_presentmon_paused(&self, paused: bool) {
        let changed = match self.state.write() {
            Ok(mut g) if g.presentmon_paused != paused => {
                g.presentmon_paused = paused;
                true
            }
            _ => false,
        };
        if changed {
            self.send_hub_control(HubControl::SetPresentMonPaused(paused));
        }
    }

    /// Turn automatic installs of vetted tuner / PawnIO-module updates on or off (stored by
    /// `hw-service`, which also runs them without the app).
    pub fn set_auto_update(&self, enabled: bool) -> Result<ComponentsOverview, ServiceError> {
        let result = match self.service.send(ServiceRequest::SetAutoUpdate { enabled }) {
            Ok(ServiceResponse::ComponentStatuses { overview }) => Ok(*overview),
            Ok(ServiceResponse::Error { error }) => Err(error),
            Ok(other) => Err(ServiceError::Internal {
                message: format!("unexpected response: {other:?}"),
            }),
            Err(e) => Err(e),
        };
        self.store_components(&result);
        result
    }

    /// Ask the service for the newest signed manifest when automatic updates are on and its last
    /// successful check is over an hour old (app start, opening the Updates page). Runs on its
    /// own thread; event-driven, no timer. The service itself also checks after start, logon and
    /// resume. With automatic updates off, only **Check for updates** asks.
    pub fn refresh_manifest_if_due_in_background(self: &std::sync::Arc<Self>) {
        let core = std::sync::Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("millivolt-manifest-refresh".into())
            .spawn(move || {
                let Ok(overview) = core.refresh_components() else {
                    return;
                };
                if overview.activity.is_some() || !overview.check_due(unix_now()) {
                    return;
                }
                match core.refresh_component_manifest() {
                    Ok(_) | Err(ServiceError::ComponentBusy) => {}
                    Err(e) => info!(error = %e, "manifest refresh not started"),
                }
            });
        if let Err(e) = spawned {
            warn!(error = %e, "could not start manifest refresh thread");
        }
    }

    /// Re-verify the installer that `hw-service` staged and start it elevated.
    ///
    /// Checks: the file is in protected storage under `downloads\millivolt-app\`, its SHA-256
    /// matches the manifest hash the service reported (read through a handle that denies writes
    /// and deletes, kept open until the process has started), and its Authenticode publisher when
    /// the manifest names one.
    pub fn launch_staged_app_installer(&self) -> Result<AppInstallerLaunch, String> {
        let overview = self
            .refresh_components()
            .map_err(|e| format!("could not reach hw-service: {e}"))?;
        let staged = overview
            .staged_app_installer
            .ok_or_else(|| "no verified Millivolt installer is downloaded yet".to_string())?;
        if self.mock_mode {
            info!(version = %staged.version, "mock mode: not launching the Millivolt installer");
            return Ok(AppInstallerLaunch::Simulated);
        }
        let path = PathBuf::from(&staged.path);
        let storage_root = storage_root();
        let expected_dir = storage_root
            .join("downloads")
            .join(ComponentId::MillivoltApp.slug());
        if !path.starts_with(&expected_dir)
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(format!("unexpected installer location {}", path.display()));
        }
        let parent = path.parent().unwrap_or(&path);
        if let millivolt_shared::StorageHealth::Insecure { reason } =
            millivolt_win32::acl::verify_storage_paths(&storage_root, &[parent, &path])
        {
            return Err(format!("installer is not in protected storage: {reason}"));
        }

        let guard = open_deny_write(&path)?;
        let actual = sha256_of(&guard)?;
        if actual != staged.sha256 {
            return Err(format!(
                "installer hash mismatch: expected {}, got {actual}",
                staged.sha256
            ));
        }
        if let Some(publisher) = staged.authenticode_publisher.as_deref() {
            millivolt_win32::authenticode::verify_authenticode_publisher(&path, publisher)?;
        }
        millivolt_win32::shell::launch_elevated(&path, "")
            .map_err(|e| format!("installer did not start: {e}"))?;
        drop(guard);
        info!(version = %staged.version, "started Millivolt installer");
        Ok(AppInstallerLaunch::Started)
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn storage_root() -> PathBuf {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("Millivolt")
}

/// Open for reading while denying other writers and deleters (`FILE_SHARE_READ` only).
fn open_deny_write(path: &Path) -> Result<std::fs::File, String> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 0x1;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|e| format!("could not open {}: {e}", path.display()))
}

fn sha256_of(file: &std::fs::File) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut reader = file;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
