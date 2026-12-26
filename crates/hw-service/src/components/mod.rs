//! Vetted Component Manager.
//!
//! `hw-service` installs **only** entries of a signature-verified manifest. Flow per install:
//! download to `downloads\<component>\<version>\` (allowlisted hosts, size cap, streaming
//! SHA-256) -> re-verify SHA-256 + Authenticode -> stop dependants -> atomic swap / official
//! installer -> smoke test -> commit, or roll back (automatic for the tuner and PawnIO modules,
//! manual for installer-based components). Hashes and signatures are re-checked immediately
//! before every installer launch. One operation runs at a time on a worker thread.

pub mod archive;
pub mod deps;
pub mod download;
pub mod records;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use millivolt_shared::{
    AUTO_UPDATE_COMPONENTS, ComponentActivity, ComponentEntry, ComponentId, ComponentManager,
    ComponentOperation, ComponentOutcome, ComponentState, ComponentStatus, ComponentsManifest,
    ComponentsOverview, FileRecovery, InstallMethod, InstallPhase, MAX_MANIFEST_BYTES,
    MAX_SIGNATURE_BYTES, ManifestSource, ManifestSummary, ServiceError, StagedAppInstaller,
    check_manifest_not_rollback, compare_versions, derive_component_state, display_version,
    verify_signed_manifest_with_any,
};
use millivolt_tuner::{
    ActiveTunerRecord, PINNED_TUNER_SHA256, PINNED_TUNER_VERSION, TUNER_EXE_NAME, TunerVersionRef,
    load_active_record, resolve_active_tuner, tuner_exe_path, verify_sha256_only,
    with_tuner_exec_lock,
};
use tracing::{error, info, warn};

use crate::cpu_sensors::{
    AMD_FAMILY17_MODULE_FILE, AMD_FAMILY17_MODULE_SHA256, INTEL_MSR_MODULE_FILE,
    INTEL_MSR_MODULE_SHA256, PAWNIO_MODULES_VERSION,
};
use deps::{ComponentDeps, PAWNIO_SERVICE_NAME, PRESENTMON_SERVICE_NAME};
use download::{download_to_memory, download_verified, sha256_file};
use records::{
    ComponentSettings, CpuSensorsPending, DeclinedVersion, InstallerPair, InstallerRef,
    ManifestMeta, ModuleSet, ModulesRecord, RECORDS_SCHEMA_VERSION, accepted_manifest_path,
    accepted_signature_path, components_state_dir, load_cpu_sensors_pending,
    load_installers_record, load_manifest_meta, load_modules_record, load_settings,
    save_cpu_sensors_pending, save_installers_record, save_manifest_meta, save_modules_record,
    save_settings, save_tuner_record, write_bytes_atomic,
};

/// Upper bound for one official installer run.
const INSTALLER_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Windows Installer (documented system binary; the vetted MSI is the payload).
const MSIEXEC: &str = r"C:\Windows\System32\msiexec.exe";
/// `ERROR_SUCCESS_REBOOT_REQUIRED` and `ERROR_SUCCESS_REBOOT_INITIATED`.
const EXIT_REBOOT_REQUIRED: i32 = 3010;
/// PawnIO setup's exit code when it declines to install because PawnIO is already installed, in
/// any version (= Win32 `ERROR_ALREADY_EXISTS`). Seen live running `PawnIO_setup.exe -install
/// -silent` (2.2.0) over 2.2.0 (2026-12-10) and over 2.0.1 (2026-12-18); the setup source is not
/// public. Installs over an installed PawnIO therefore uninstall first (`replace_pawnio`).
const PAWNIO_EXIT_ALREADY_INSTALLED: i32 = 183;
const EXIT_REBOOT_INITIATED: i32 = 1641;
/// `ERROR_UNKNOWN_PRODUCT` from `msiexec /x` when the product is already gone.
const EXIT_UNKNOWN_PRODUCT: i32 = 1605;
/// Two boot times (now minus the uptime) this close belong to the same boot.
const SAME_BOOT_TOLERANCE_S: u64 = 120;

/// A vetted PawnIO setup on disk. Its hash and publisher are checked again right before it runs.
#[derive(Clone, Copy, Debug)]
struct PawnIoSetup<'a> {
    version: &'a str,
    exe: &'a Path,
    sha256: &'a str,
    publisher: Option<&'a str>,
}

/// Static configuration of the Component Manager.
#[derive(Clone, Debug)]
pub struct ComponentManagerConfig {
    pub storage_root: PathBuf,
    /// Directory holding the installer-bundled manifest pair (next to the service exe).
    pub bundled_manifest_dir: Option<PathBuf>,
    /// Base64 minisign public keys that may sign manifests (primary + backup; any one verifies).
    pub public_keys: Vec<String>,
    pub key_is_dev: bool,
    /// Version of the running Millivolt build.
    pub running_version: String,
    pub manifest_url: String,
    pub signature_url: String,
    /// Run operations inline inside `start_*` (unit tests).
    pub synchronous: bool,
}

impl ComponentManagerConfig {
    pub fn production(storage_root: PathBuf, bundled_manifest_dir: Option<PathBuf>) -> Self {
        Self {
            storage_root,
            bundled_manifest_dir,
            public_keys: millivolt_shared::MANIFEST_PUBLIC_KEYS
                .iter()
                .map(|k| k.to_string())
                .collect(),
            key_is_dev: millivolt_shared::MANIFEST_KEY_IS_DEV,
            running_version: env!("CARGO_PKG_VERSION").to_string(),
            manifest_url: millivolt_shared::MANIFEST_RELEASE_URL.to_string(),
            signature_url: millivolt_shared::MANIFEST_SIGNATURE_RELEASE_URL.to_string(),
            synchronous: false,
        }
    }
}

struct Accepted {
    manifest: ComponentsManifest,
    source: ManifestSource,
}

#[derive(Default)]
struct MgrState {
    accepted: Option<Accepted>,
    manifest_error: Option<String>,
    activity: Option<ComponentActivity>,
    last_outcome: Option<ComponentOutcome>,
    pending_reboot: bool,
    /// Smoke-test failures after an installer already ran (cleared by a successful install).
    unhealthy: HashMap<ComponentId, String>,
    /// `state\components\settings.json` (auto-update on by default).
    settings: ComponentSettings,
    /// When the last successful manifest refresh finished (in memory: every service start
    /// checks once).
    last_checked_unix_s: Option<u64>,
    /// `cpu-sensors-pending.json`: the PawnIO modules wait for a restart.
    cpu_sensors_pending: Option<CpuSensorsPending>,
    /// Versions whose automatic install failed; skipped until a newer manifest, service restart,
    /// or manual install (CMP-8).
    failed_auto_versions: HashMap<ComponentId, String>,
}

struct Inner {
    cfg: ComponentManagerConfig,
    deps: ComponentDeps,
    settings_recovery: Option<FileRecovery>,
    settings_lock: Mutex<()>,
    state: Mutex<MgrState>,
}

/// Production [`ComponentManager`].
pub struct RealComponentManager {
    inner: Arc<Inner>,
}

impl RealComponentManager {
    pub fn new(cfg: ComponentManagerConfig, deps: ComponentDeps) -> Self {
        let (settings, settings_recovery) = load_settings(&cfg.storage_root);
        let cpu_sensors_pending = load_cpu_sensors_pending(&cfg.storage_root);
        let inner = Arc::new(Inner {
            cfg,
            deps,
            settings_recovery,
            settings_lock: Mutex::new(()),
            state: Mutex::new(MgrState {
                settings,
                cpu_sensors_pending,
                ..MgrState::default()
            }),
        });
        inner.load_initial_manifest();
        if inner.cfg.key_is_dev {
            warn!("manifest verification key is the DEVELOPMENT key (not for release builds)");
        }
        Self { inner }
    }
}

fn lock(m: &Mutex<MgrState>) -> MutexGuard<'_, MgrState> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failed(message: impl Into<String>) -> ServiceError {
    ServiceError::ComponentFailed {
        message: message.into(),
    }
}

impl ComponentManager for RealComponentManager {
    fn overview(&self) -> ComponentsOverview {
        self.inner.overview()
    }

    fn activity(&self) -> Option<ComponentActivity> {
        lock(&self.inner.state).activity.clone()
    }

    fn pending_reboot(&self) -> bool {
        lock(&self.inner.state).pending_reboot
    }

    fn start_install(&self, component: ComponentId) -> Result<(), ServiceError> {
        if !component.service_managed() {
            return Err(ServiceError::ComponentNotServiceManaged { component });
        }
        self.inner.check_installable(component)?;
        Inner::start(&self.inner, ComponentOperation::Install, Some(component))
    }

    fn start_install_cpu_sensors(&self) -> Result<(), ServiceError> {
        // A working driver of any version is kept, so only a missing or broken one needs a
        // vetted driver entry this Millivolt may install.
        let first = if self.inner.pawnio_driver_works() {
            ComponentId::PawnIoModules
        } else {
            self.inner.check_installable(ComponentId::PawnIoDriver)?;
            ComponentId::PawnIoDriver
        };
        self.inner.check_installable(ComponentId::PawnIoModules)?;
        Inner::start(
            &self.inner,
            ComponentOperation::InstallCpuSensors,
            Some(first),
        )
    }

    fn start_rollback(&self, component: ComponentId) -> Result<(), ServiceError> {
        if !component.service_managed() {
            return Err(ServiceError::ComponentNotServiceManaged { component });
        }
        if component == ComponentId::MillivoltApp {
            return Err(failed(
                "Millivolt itself is rolled back by reinstalling an older installer",
            ));
        }
        Inner::start(&self.inner, ComponentOperation::Rollback, Some(component))
    }

    fn start_remove(&self, component: ComponentId) -> Result<(), ServiceError> {
        if component == ComponentId::SimpleNvidiaUndervolt {
            return Err(failed(
                "Millivolt needs simple-nvidia-undervolt, so it can't be removed",
            ));
        }
        if !component.removable() {
            return Err(failed(format!(
                "{} can't be removed here",
                component.display_name()
            )));
        }
        if self.inner.installed_version(component).is_none() {
            return Err(failed(format!(
                "{} is not installed",
                component.display_name()
            )));
        }
        Inner::start(&self.inner, ComponentOperation::Remove, Some(component))
    }

    fn start_refresh_manifest(&self) -> Result<(), ServiceError> {
        Inner::start(&self.inner, ComponentOperation::RefreshManifest, None)
    }

    fn set_auto_update(&self, enabled: bool) -> Result<(), ServiceError> {
        self.inner
            .update_settings(|s| s.auto_update = enabled)
            .map_err(failed)?;
        info!(enabled, "automatic component updates setting changed");
        Ok(())
    }

    fn settings_recovery(&self) -> Option<FileRecovery> {
        self.inner.settings_recovery.clone()
    }

    fn check_if_due(&self) -> bool {
        let due = {
            let st = lock(&self.inner.state);
            // With automatic updates off, only the user's own "Check for updates" contacts
            // GitHub (privacy: no data sent to systems the user didn't choose).
            st.settings.auto_update
                && st.activity.is_none()
                && st.last_checked_unix_s.is_none_or(|t| {
                    self.inner.now().saturating_sub(t)
                        >= millivolt_shared::AUTO_CHECK_MIN_INTERVAL_S
                })
        };
        if !due {
            return false;
        }
        info!("automatic check for a newer components manifest");
        Inner::start(&self.inner, ComponentOperation::RefreshManifest, None).is_ok()
    }

    fn resume_pending_install(&self) -> bool {
        let (pending, busy, restart_outstanding) = {
            let st = lock(&self.inner.state);
            (
                st.cpu_sensors_pending.clone(),
                st.activity.is_some(),
                st.pending_reboot,
            )
        };
        // `pending_reboot` lives in memory: while it is set, Windows hasn't restarted yet.
        let Some(pending) = pending else {
            return false;
        };
        if busy || restart_outstanding {
            return false;
        }
        if self.inner.pawnio_driver_works() {
            info!("the PawnIO driver works after the restart; installing the CPU sensor modules");
            return Inner::start(
                &self.inner,
                ComponentOperation::InstallCpuSensors,
                Some(ComponentId::PawnIoModules),
            )
            .is_ok();
        }
        // A service restart before Windows restarted: keep waiting.
        let Some(boot) = self.inner.deps.probe.boot_time_unix_s() else {
            return false;
        };
        if boot.abs_diff(pending.requested_in_boot_unix_s) <= SAME_BOOT_TOLERANCE_S {
            return false;
        }
        warn!("the PawnIO driver doesn't work after the restart; not installing the modules");
        self.inner.set_cpu_sensors_pending(None);
        let now = self.inner.now();
        lock(&self.inner.state).last_outcome = Some(ComponentOutcome {
            operation: ComponentOperation::InstallCpuSensors,
            component: Some(ComponentId::PawnIoModules),
            success: false,
            message: "The PawnIO driver isn't working after the restart, so the CPU sensor \
                      modules weren't installed. Try Install PawnIO CPU sensors again"
                .into(),
            finished_at_unix_s: now,
        });
        false
    }
}

impl Inner {
    fn root(&self) -> &Path {
        &self.cfg.storage_root
    }

    fn now(&self) -> u64 {
        self.deps.clock.now_unix_s()
    }

    /// Whether `component` can be installed: listed in the accepted signed manifest, and that
    /// entry allows the running Millivolt version.
    fn check_installable(&self, component: ComponentId) -> Result<(), ServiceError> {
        let st = lock(&self.state);
        let Some(acc) = st.accepted.as_ref() else {
            return Err(failed(
                "no signature-verified components manifest is available",
            ));
        };
        let Some(entry) = acc.manifest.entry(component) else {
            return Err(failed(format!(
                "{} is not listed in the vetted manifest",
                component.display_name()
            )));
        };
        let min = entry.effective_min_version(&acc.manifest);
        if component != ComponentId::MillivoltApp
            && compare_versions(&self.cfg.running_version, min).is_lt()
        {
            return Err(failed(format!(
                "{} {} requires Millivolt v{min} or newer",
                component.display_name(),
                entry.version
            )));
        }
        Ok(())
    }

    /// The PawnIO driver is installed, its service runs and the device opens.
    fn pawnio_driver_works(&self) -> bool {
        self.deps.probe.pawnio_installed_version().is_some()
            && self.deps.probe.service_running(PAWNIO_SERVICE_NAME)
            && self.deps.dependants.pawnio_device_smoke().is_ok()
    }

    /// Record (`Some`) or forget (`None`) that the PawnIO modules wait for a restart.
    fn set_cpu_sensors_pending(&self, pending: Option<CpuSensorsPending>) {
        if let Err(e) = save_cpu_sensors_pending(self.root(), pending.as_ref()) {
            warn!(error = %e, "couldn't save the waiting CPU sensors install");
        }
        lock(&self.state).cpu_sensors_pending = pending;
    }

    /// Point the running operation at the next component (a new download starts).
    fn set_activity_component(&self, id: ComponentId) {
        if let Some(a) = lock(&self.state).activity.as_mut() {
            a.component = Some(id);
            a.phase = InstallPhase::Downloading;
            a.bytes_done = 0;
            a.bytes_total = None;
        }
    }

    fn start(
        this: &Arc<Self>,
        operation: ComponentOperation,
        component: Option<ComponentId>,
    ) -> Result<(), ServiceError> {
        this.begin(operation, component)?;
        let worker = Arc::clone(this);
        let job = move || {
            worker.run(operation, component, false);
            // Every check (manual, app start or event-driven) is followed by the automatic
            // updates against the accepted signed list, also when no newer list was found (e.g.
            // GitHub unreachable, or a newer list arrived with an upgraded install).
            if operation == ComponentOperation::RefreshManifest {
                worker.run_auto_updates();
            }
        };
        if this.cfg.synchronous {
            job();
            return Ok(());
        }
        if let Err(e) = std::thread::Builder::new()
            .name("component-manager".into())
            .spawn(job)
        {
            lock(&this.state).activity = None;
            return Err(failed(format!("could not start worker thread: {e}")));
        }
        Ok(())
    }

    /// Claim the single operation slot (`ComponentBusy` if taken).
    fn begin(
        &self,
        operation: ComponentOperation,
        component: Option<ComponentId>,
    ) -> Result<(), ServiceError> {
        {
            let mut st = lock(&self.state);
            if st.activity.is_some() {
                return Err(ServiceError::ComponentBusy);
            }
            st.activity = Some(ComponentActivity {
                operation,
                component,
                phase: match operation {
                    ComponentOperation::Install | ComponentOperation::InstallCpuSensors => {
                        InstallPhase::Downloading
                    }
                    ComponentOperation::Rollback => InstallPhase::RollingBack,
                    ComponentOperation::Remove => InstallPhase::Removing,
                    ComponentOperation::RefreshManifest => InstallPhase::FetchingManifest,
                },
                bytes_done: 0,
                bytes_total: None,
                started_at_unix_s: self.now(),
            });
        }
        info!(?operation, ?component, "component operation started");
        Ok(())
    }

    /// Run a claimed operation to completion on the current thread; returns success.
    fn run(
        &self,
        operation: ComponentOperation,
        component: Option<ComponentId>,
        auto: bool,
    ) -> bool {
        let result = match (operation, component) {
            (ComponentOperation::Install, Some(id)) => self.do_install(id),
            (ComponentOperation::Rollback, Some(id)) => self.do_rollback(id),
            (ComponentOperation::Remove, Some(id)) => self.do_remove(id),
            (ComponentOperation::InstallCpuSensors, _) => self.do_install_cpu_sensors(),
            (ComponentOperation::RefreshManifest, _) => self.do_refresh(),
            _ => Err("invalid component operation".to_string()),
        };
        let ok = result.is_ok();
        let component = if operation == ComponentOperation::InstallCpuSensors {
            // The outcome belongs to the whole action, reported on the modules' row.
            if ok && !auto {
                self.remember_user_choice(ComponentOperation::Install, ComponentId::PawnIoDriver);
            }
            Some(ComponentId::PawnIoModules)
        } else {
            component
        };
        if ok
            && !auto
            && let Some(id) = component
        {
            let choice = match operation {
                ComponentOperation::InstallCpuSensors => ComponentOperation::Install,
                other => other,
            };
            self.remember_user_choice(choice, id);
        }
        let result = if auto {
            result
                .map(|m| format!("Updated automatically: {m}"))
                .map_err(|e| format!("Automatic update failed: {e}"))
        } else {
            result
        };
        self.finish(operation, component, result);
        ok
    }

    /// Atomically read-modify-save-update `state\components\settings.json` under `settings_lock`
    /// so concurrent callers (`set_auto_update`, `remember_user_choice`) cannot overwrite each other (CMP-16).
    fn update_settings(&self, mutate: impl FnOnce(&mut ComponentSettings)) -> Result<(), String> {
        let _guard = self
            .settings_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut settings = lock(&self.state).settings.clone();
        let before = settings.clone();
        mutate(&mut settings);
        if settings == before {
            return Ok(());
        }
        save_settings(self.root(), &settings)?;
        lock(&self.state).settings = settings;
        Ok(())
    }

    /// A rollback declines the vetted version for automatic updates; installing by hand takes
    /// the decline back.
    fn remember_user_choice(&self, operation: ComponentOperation, id: ComponentId) {
        let vetted = self.vetted_entry(id).ok().map(|e| e.version);
        if let Err(e) = self.update_settings(|settings| {
            settings.declined.retain(|d| d.component != id);
            if operation == ComponentOperation::Rollback
                && let Some(ref version) = vetted
            {
                info!(component = ?id, %version, "rolled back by hand; automatic updates skip this version");
                settings.declined.push(DeclinedVersion {
                    component: id,
                    version: version.clone(),
                });
            }
        }) {
            warn!(error = %e, "couldn't save the component settings");
        }
    }

    /// After a check: install vetted updates of [`AUTO_UPDATE_COMPONENTS`] that are
    /// already installed (each restores itself if its smoke test fails), and download a vetted
    /// Millivolt installer so it is one click away. Never touches PresentMon or the PawnIO
    /// driver, and never runs the Millivolt installer (it needs UAC).
    fn run_auto_updates(&self) {
        let (settings, failed_auto) = {
            let st = lock(&self.state);
            (st.settings.clone(), st.failed_auto_versions.clone())
        };
        if !settings.auto_update {
            return;
        }
        let overview = self.overview();
        let driver_present = overview
            .status(ComponentId::PawnIoDriver)
            .is_some_and(|d| d.installed_version.is_some());
        let mut due: Vec<ComponentId> = AUTO_UPDATE_COMPONENTS
            .into_iter()
            .filter(|id| {
                overview.status(*id).is_some_and(|s| {
                    s.state == ComponentState::UpdateAvailable
                        && s.installed_version.is_some()
                        && !s.vetted_version.as_deref().is_some_and(|v| {
                            settings.is_declined(*id, v)
                                || failed_auto.get(id).is_some_and(|fv| fv == v)
                        })
                })
            })
            .filter(|id| *id != ComponentId::PawnIoModules || driver_present)
            .collect();
        let app_staged = overview
            .staged_app_installer
            .as_ref()
            .map(|a| a.version.clone());
        if let Some(app) = overview.status(ComponentId::MillivoltApp)
            && app.state == ComponentState::UpdateAvailable
            && app.vetted_version != app_staged
            && !app.vetted_version.as_deref().is_some_and(|v| {
                failed_auto
                    .get(&ComponentId::MillivoltApp)
                    .is_some_and(|fv| fv == v)
            })
        {
            due.push(ComponentId::MillivoltApp);
        }
        for id in due {
            // Re-check auto_update before each item so turning it off takes effect immediately (CMP-16).
            if !lock(&self.state).settings.auto_update {
                return;
            }
            if self.begin(ComponentOperation::Install, Some(id)).is_err() {
                // Something else started meanwhile; the next check picks this up.
                return;
            }
            let vetted_ver = self.vetted_entry(id).ok().map(|e| e.version);
            info!(component = ?id, "installing a vetted update automatically");
            let ok = self.run(ComponentOperation::Install, Some(id), true);
            if !ok && let Some(v) = vetted_ver {
                lock(&self.state).failed_auto_versions.insert(id, v);
            }
        }
    }

    fn finish(
        &self,
        operation: ComponentOperation,
        component: Option<ComponentId>,
        result: Result<String, String>,
    ) {
        match &result {
            Ok(msg) => info!(?operation, ?component, %msg, "component operation finished"),
            Err(msg) => error!(?operation, ?component, %msg, "component operation failed"),
        }
        let now = self.now();
        let mut st = lock(&self.state);
        st.activity = None;
        let (success, message) = match result {
            Ok(m) => (true, m),
            Err(m) => (false, m),
        };
        if operation == ComponentOperation::RefreshManifest {
            st.manifest_error = (!success).then(|| message.clone());
            if success {
                st.last_checked_unix_s = Some(now);
            }
        }
        st.last_outcome = Some(ComponentOutcome {
            operation,
            component,
            success,
            message,
            finished_at_unix_s: now,
        });
    }

    fn set_phase(&self, phase: InstallPhase, bytes_total: Option<u64>) {
        if let Some(a) = lock(&self.state).activity.as_mut() {
            a.phase = phase;
            if bytes_total.is_some() {
                a.bytes_total = bytes_total;
                a.bytes_done = 0;
            }
        }
    }

    fn set_progress(&self, done: u64) {
        if let Some(a) = lock(&self.state).activity.as_mut() {
            a.bytes_done = done;
        }
    }

    fn vetted_entry(&self, id: ComponentId) -> Result<ComponentEntry, String> {
        lock(&self.state)
            .accepted
            .as_ref()
            .and_then(|a| a.manifest.entry(id).cloned())
            .ok_or_else(|| format!("{} is not in the vetted manifest", id.display_name()))
    }

    fn ensure_storage_healthy(&self) -> Result<(), String> {
        self.deps
            .fs
            .verify(self.root(), &[])
            .map_err(|e| format!("protected storage is insecure: {e}"))
    }

    // -----------------------------------------------------------------------
    // Manifest adoption (signature + anti-rollback)
    // -----------------------------------------------------------------------

    fn load_initial_manifest(&self) {
        let root = self.root().to_path_buf();
        let meta = load_manifest_meta(&root);
        let floor = meta.as_ref().map(|m| m.highest_accepted_version);

        let stored = std::fs::read(accepted_manifest_path(&root))
            .ok()
            .zip(std::fs::read_to_string(accepted_signature_path(&root)).ok());
        if let Some((body, sig)) = stored {
            match verify_signed_manifest_with_any(&body, &sig, &self.cfg.public_keys) {
                Ok(m) if floor.is_none_or(|f| m.manifest_version >= f) => {
                    let source = meta
                        .as_ref()
                        .map_or(ManifestSource::Downloaded, |m| m.source);
                    info!(
                        version = m.manifest_version,
                        ?source,
                        "loaded accepted components manifest"
                    );
                    lock(&self.state).accepted = Some(Accepted {
                        manifest: m,
                        source,
                    });
                }
                Ok(m) => {
                    warn!(
                        version = m.manifest_version,
                        ?floor,
                        "stored manifest is older than the anti-rollback floor; ignoring it"
                    );
                }
                Err(e) => {
                    warn!(error = %e, "stored components manifest failed verification; ignoring it");
                    lock(&self.state).manifest_error =
                        Some(format!("stored manifest rejected: {e}"));
                }
            }
        }

        let Some(dir) = self.cfg.bundled_manifest_dir.clone() else {
            return;
        };
        let body = std::fs::read(dir.join(millivolt_shared::BUNDLED_MANIFEST_FILE));
        let sig =
            std::fs::read_to_string(dir.join(millivolt_shared::BUNDLED_MANIFEST_SIGNATURE_FILE));
        let (Ok(body), Ok(sig)) = (body, sig) else {
            return;
        };
        match self.adopt_manifest(&body, &sig, ManifestSource::Bundled) {
            Ok(msg) => info!(%msg, "bundled components manifest checked"),
            Err(e) => {
                warn!(error = %e, "bundled components manifest not adopted");
                let mut st = lock(&self.state);
                if st.accepted.is_none() {
                    st.manifest_error = Some(format!("bundled manifest rejected: {e}"));
                }
            }
        }
    }

    /// Verify and (if strictly newer) persist + adopt a manifest pair.
    fn adopt_manifest(
        &self,
        body: &[u8],
        signature: &str,
        source: ManifestSource,
    ) -> Result<String, String> {
        let manifest = verify_signed_manifest_with_any(body, signature, &self.cfg.public_keys)
            .map_err(|e| e.to_string())?;
        let root = self.root().to_path_buf();
        let meta = load_manifest_meta(&root);
        let floor = meta.as_ref().map(|m| m.highest_accepted_version);
        let current = {
            let st = lock(&self.state);
            st.accepted.as_ref().map(|a| a.manifest.manifest_version)
        };
        let effective = current.max(floor);
        let body_sha = {
            use sha2::Digest;
            format!("{:x}", sha2::Sha256::digest(body))
        };
        let mut same_content_resigned = false;
        if effective == Some(manifest.manifest_version) {
            let stored = std::fs::read(accepted_manifest_path(&root)).ok();
            let hash_matches = meta
                .as_ref()
                .and_then(|m| m.accepted_body_sha256.as_deref())
                == Some(body_sha.as_str());
            if stored.as_deref() == Some(body) || hash_matches {
                if current == Some(manifest.manifest_version) && stored.as_deref() == Some(body) {
                    return Ok(format!(
                        "Manifest v{} is already the newest",
                        manifest.manifest_version
                    ));
                }
                // Identical content (or matching recorded SHA-256 after a missing/damaged body)
                // is not a rollback, so adopt and heal it with this valid signature (CMP-1).
                same_content_resigned = true;
            }
        }
        if !same_content_resigned {
            check_manifest_not_rollback(effective, manifest.manifest_version)
                .map_err(|e| e.to_string())?;
        }

        self.deps
            .fs
            .create_dir_all(&root, &components_state_dir(&root))?;
        write_bytes_atomic(&accepted_manifest_path(&root), body)?;
        write_bytes_atomic(&accepted_signature_path(&root), signature.as_bytes())?;
        save_manifest_meta(
            &root,
            &ManifestMeta {
                schema_version: RECORDS_SCHEMA_VERSION,
                source,
                highest_accepted_version: manifest.manifest_version,
                accepted_body_sha256: Some(body_sha),
            },
        )?;
        let version = manifest.manifest_version;
        let mut st = lock(&self.state);
        st.accepted = Some(Accepted { manifest, source });
        st.manifest_error = None;
        st.failed_auto_versions.clear();
        Ok(format!("Accepted manifest v{version}"))
    }

    fn do_refresh(&self) -> Result<String, String> {
        self.set_phase(InstallPhase::FetchingManifest, None);
        let http = self.deps.http.as_ref();
        let sig = download_to_memory(http, &self.cfg.signature_url, MAX_SIGNATURE_BYTES as u64)
            .map_err(|e| {
                if download::is_not_found(&e) {
                    format!(
                        "Millivolt's GitHub Releases have no signed list yet ({e}); the verified \
                         list that came with this install stays in use"
                    )
                } else {
                    format!("manifest signature download failed: {e}")
                }
            })?;
        let sig =
            String::from_utf8(sig).map_err(|_| "manifest signature is not UTF-8".to_string())?;
        let body = download_to_memory(http, &self.cfg.manifest_url, MAX_MANIFEST_BYTES as u64)
            .map_err(|e| format!("manifest download failed: {e}"))?;
        self.set_phase(InstallPhase::Verifying, None);
        self.adopt_manifest(&body, &sig, ManifestSource::Downloaded)
    }

    // -----------------------------------------------------------------------
    // Download + verification
    // -----------------------------------------------------------------------

    fn staging_dir(&self, id: ComponentId, version: &str) -> PathBuf {
        self.root().join("downloads").join(id.slug()).join(version)
    }

    /// Re-check a staged file right before use: protected location, SHA-256, Authenticode.
    fn verify_staged(
        &self,
        path: &Path,
        sha256: &str,
        publisher: Option<&str>,
    ) -> Result<(), String> {
        let parent = path.parent().unwrap_or(path);
        self.deps
            .fs
            .verify(self.root(), &[parent, path])
            .map_err(|e| format!("staged file is not in protected storage: {e}"))?;
        let actual = sha256_file(path)?;
        if actual != sha256 {
            return Err(format!(
                "SHA-256 mismatch for {}: expected {sha256}, got {actual}",
                path.display()
            ));
        }
        if let Some(publisher) = publisher {
            self.deps.authenticode.verify_publisher(path, publisher)?;
        }
        Ok(())
    }

    fn stage_artifact(&self, id: ComponentId, entry: &ComponentEntry) -> Result<PathBuf, String> {
        let artifact = entry
            .artifacts
            .first()
            .ok_or_else(|| "manifest entry has no artifact".to_string())?;
        let dir = self.staging_dir(id, &entry.version);
        self.deps.fs.create_dir_all(self.root(), &dir)?;
        let path = dir.join(&artifact.file);
        self.set_phase(InstallPhase::Downloading, Some(artifact.size));
        let reusable = path.is_file() && sha256_file(&path).is_ok_and(|h| h == artifact.sha256);
        if reusable {
            info!(path = %path.display(), "reusing already-downloaded vetted artifact");
            self.set_progress(artifact.size);
        } else {
            let _ = std::fs::remove_file(&path);
            download_verified(
                self.deps.http.as_ref(),
                &artifact.url,
                &path,
                artifact.size,
                &artifact.sha256,
                &mut |n| self.set_progress(n),
            )?;
        }
        self.deps.fs.protect(&path)?;
        self.set_phase(InstallPhase::Verifying, None);
        self.verify_staged(
            &path,
            &artifact.sha256,
            entry.authenticode_publisher.as_deref(),
        )?;
        Ok(path)
    }

    // -----------------------------------------------------------------------
    // Install
    // -----------------------------------------------------------------------

    fn do_install(&self, id: ComponentId) -> Result<String, String> {
        self.ensure_storage_healthy()?;
        let entry = self.vetted_entry(id)?;
        let staged = self.stage_artifact(id, &entry)?;
        let result = match entry.install_method {
            InstallMethod::TunerExecutable => self.install_tuner(&entry, &staged),
            InstallMethod::PawnIoModulesArchive => self.install_modules(&entry, &staged),
            InstallMethod::PawnIoSetup => self.install_pawnio_driver(&entry, &staged),
            InstallMethod::PresentMonMsi => self.install_presentmon(&entry, &staged),
            InstallMethod::AppInstaller => self.stage_app(&entry, &staged),
            InstallMethod::StreamDeckPluginPackage => {
                Err("the Stream Deck plugin is installed by the desktop app".into())
            }
        };
        if result.is_ok() {
            let mut st = lock(&self.state);
            st.unhealthy.remove(&id);
            st.failed_auto_versions.remove(&id);
            drop(st);
            if id == ComponentId::PawnIoModules {
                self.set_cpu_sensors_pending(None);
            }
        }
        result
    }

    /// **Install PawnIO CPU sensors**: the PawnIO driver when it is missing or not working (a
    /// working driver of any version is kept), then the modules. When the driver's setup asks for
    /// a restart, the modules wait for it (`cpu-sensors-pending.json`, see
    /// `resume_pending_install`).
    fn do_install_cpu_sensors(&self) -> Result<String, String> {
        let mut messages = Vec::new();
        if !self.pawnio_driver_works() {
            self.set_activity_component(ComponentId::PawnIoDriver);
            let driver = self.do_install(ComponentId::PawnIoDriver)?;
            if !self.pawnio_driver_works() {
                // Installed, but the setup asked for a restart before the driver runs.
                let boot = self.deps.probe.boot_time_unix_s().unwrap_or(0);
                self.set_cpu_sensors_pending(Some(CpuSensorsPending {
                    schema_version: RECORDS_SCHEMA_VERSION,
                    requested_in_boot_unix_s: boot,
                }));
                return Ok(format!(
                    "{driver}. The CPU sensor modules install after the restart"
                ));
            }
            messages.push(driver);
        }
        self.set_activity_component(ComponentId::PawnIoModules);
        // `do_install(PawnIoModules)` clears `cpu-sensors-pending.json` once modules succeed (CMP-7).
        messages.push(self.do_install(ComponentId::PawnIoModules)?);
        Ok(messages.join("; "))
    }

    fn install_tuner(&self, entry: &ComponentEntry, staged: &Path) -> Result<String, String> {
        let sha = entry.artifacts[0].sha256.clone();
        let root = self.root().to_path_buf();
        self.set_phase(InstallPhase::Installing, None);
        let dest = tuner_exe_path(&root, &entry.version);
        let dest_dir = dest
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root.clone());
        let current = resolve_active_tuner(&root);
        let recorded = load_active_record(&root).ok().flatten();
        let replacing_active = recorded
            .as_ref()
            .map_or(current.version == entry.version, |r| {
                r.active.version == entry.version
            });
        self.deps.fs.create_dir_all(&root, &dest_dir)?;
        // Retain the signed evidence for this version across manifest refreshes.
        for source in [
            accepted_manifest_path(&root),
            accepted_signature_path(&root),
        ] {
            let name = source.file_name().ok_or("missing manifest filename")?;
            copy_atomic(&source, &dest_dir.join(name))?;
        }
        with_tuner_exec_lock(|| copy_atomic(staged, &dest))?;
        self.deps.fs.protect(&dest)?;

        self.set_phase(InstallPhase::SmokeTest, None);
        if let Err(e) = self.deps.tuner_smoke.smoke(&dest, &sha) {
            if !replacing_active {
                let _ = std::fs::remove_dir_all(&dest_dir);
            }
            return Err(format!(
                "smoke test of simple-nvidia-undervolt {} failed; the previous version stays active: {e}",
                entry.version
            ));
        }

        self.set_phase(InstallPhase::Finalizing, None);
        let existing = load_active_record(&root).ok().flatten();
        let previous = if !replacing_active && current.exe.is_file() {
            Some(TunerVersionRef {
                version: current.version.clone(),
                sha256: current.sha256,
            })
        } else {
            existing.and_then(|r| r.previous)
        };
        let record = ActiveTunerRecord {
            schema_version: millivolt_tuner::ACTIVE_RECORD_SCHEMA_VERSION,
            active: TunerVersionRef {
                version: entry.version.clone(),
                sha256: sha,
            },
            previous,
        };
        self.deps
            .fs
            .create_dir_all(&root, &components_state_dir(&root))?;
        with_tuner_exec_lock(|| save_tuner_record(&root, &record))?;
        Ok(format!(
            "Installed simple-nvidia-undervolt {}",
            entry.version
        ))
    }

    fn install_modules(&self, entry: &ComponentEntry, staged: &Path) -> Result<String, String> {
        if self.deps.probe.pawnio_installed_version().is_none() {
            return Err("install the PawnIO driver before its modules".into());
        }
        let root = self.root().to_path_buf();
        let artifact = &entry.artifacts[0];
        self.set_phase(InstallPhase::Installing, None);
        let extract_dir = staged
            .parent()
            .map(|p| p.join("extracted"))
            .ok_or_else(|| "bad staging path".to_string())?;
        let _ = std::fs::remove_dir_all(&extract_dir);
        self.deps.fs.create_dir_all(&root, &extract_dir)?;
        archive::extract_vetted_members(staged, &artifact.extract, &extract_dir)?;
        let new_set = ModuleSet {
            version: entry.version.clone(),
            files: artifact
                .extract
                .iter()
                .map(|x| (x.file.clone(), x.sha256.clone()))
                .collect(),
        };
        let current_set = self.current_module_set();
        // Reinstalling the version that is already active (a repair, or the first install over the
        // files staged at setup) must not keep it as its own rollback target: back it up aside
        // and leave the real previous version, if any, in `pawnio-modules-previous\`.
        let same_version = current_set
            .as_ref()
            .is_some_and(|c| c.version == new_set.version);
        let (backup, kept_previous) = if same_version {
            (
                self.root().join("pawnio-modules-reinstall"),
                load_modules_record(&root)
                    .and_then(|r| r.previous)
                    .filter(|p| p.version != new_set.version),
            )
        } else {
            (self.previous_modules_dir(), current_set.clone())
        };
        // What the record keeps as `previous` if the new files have to be taken out again.
        let previous_after_restore = if same_version {
            kept_previous.clone()
        } else {
            None
        };

        self.set_phase(InstallPhase::StoppingDependants, None);
        self.deps.dependants.suspend_pawnio();
        self.set_phase(InstallPhase::Installing, None);
        let swapped = self.replace_modules(
            &extract_dir,
            &new_set,
            current_set.as_ref(),
            &backup,
            kept_previous,
        );
        if let Err(e) = swapped {
            let _ = self.restore_modules(
                current_set.as_ref(),
                &new_set,
                &backup,
                previous_after_restore,
            );
            self.deps.dependants.resume_pawnio();
            return Err(e);
        }
        self.deps.dependants.resume_pawnio();

        self.set_phase(InstallPhase::SmokeTest, None);
        if let Err(e) = self.deps.dependants.pawnio_sensor_smoke() {
            self.set_phase(InstallPhase::RollingBack, None);
            self.deps.dependants.suspend_pawnio();
            let restored = self.restore_modules(
                current_set.as_ref(),
                &new_set,
                &backup,
                previous_after_restore,
            );
            self.deps.dependants.resume_pawnio();
            return Err(match restored {
                Ok(()) => format!(
                    "PawnIO modules {} failed the smoke test and were rolled back: {e}",
                    entry.version
                ),
                Err(r) => format!(
                    "PawnIO modules {} failed the smoke test ({e}) and the rollback also failed: {r}",
                    entry.version
                ),
            });
        }
        let _ = std::fs::remove_dir_all(&extract_dir);
        if same_version {
            let _ = std::fs::remove_dir_all(&backup);
        }
        Ok(format!("Installed PawnIO modules {}", entry.version))
    }

    fn modules_dir(&self) -> PathBuf {
        self.root().join("pawnio-modules")
    }

    fn previous_modules_dir(&self) -> PathBuf {
        self.root().join("pawnio-modules-previous")
    }

    /// Active module set: the record, else the M2-pinned files if present and unmodified.
    fn current_module_set(&self) -> Option<ModuleSet> {
        if let Some(rec) = load_modules_record(self.root()) {
            return Some(rec.active);
        }
        let dir = self.modules_dir();
        let files: BTreeMap<String, String> = [
            (AMD_FAMILY17_MODULE_FILE, AMD_FAMILY17_MODULE_SHA256),
            (INTEL_MSR_MODULE_FILE, INTEL_MSR_MODULE_SHA256),
        ]
        .into_iter()
        .filter(|(f, sha)| sha256_file(&dir.join(f)).is_ok_and(|h| h == *sha))
        .map(|(f, sha)| (f.to_string(), sha.to_string()))
        .collect();
        (!files.is_empty()).then(|| ModuleSet {
            version: PAWNIO_MODULES_VERSION.to_string(),
            files,
        })
    }

    /// Move the current files to `backup` (normally `pawnio-modules-previous\`), copy the new
    /// ones in, and record the new set with `previous` as its rollback target.
    fn replace_modules(
        &self,
        extract_dir: &Path,
        new_set: &ModuleSet,
        current: Option<&ModuleSet>,
        backup: &Path,
        previous: Option<ModuleSet>,
    ) -> Result<(), String> {
        let root = self.root().to_path_buf();
        let active = self.modules_dir();
        let prev = backup.to_path_buf();
        let _ = std::fs::remove_dir_all(&prev);
        self.deps.fs.create_dir_all(&root, &prev)?;
        self.deps.fs.create_dir_all(&root, &active)?;
        if let Some(cur) = current {
            for name in cur.files.keys() {
                let from = active.join(name);
                if from.is_file() {
                    std::fs::rename(&from, prev.join(name))
                        .map_err(|e| format!("move {} aside: {e}", from.display()))?;
                }
            }
        }
        for name in new_set.files.keys() {
            let dest = active.join(name);
            copy_atomic(&extract_dir.join(name), &dest)?;
            self.deps.fs.protect(&dest)?;
        }
        self.deps
            .fs
            .create_dir_all(&root, &components_state_dir(&root))?;
        save_modules_record(
            &root,
            &ModulesRecord {
                schema_version: RECORDS_SCHEMA_VERSION,
                active: new_set.clone(),
                previous,
            },
        )
    }

    /// Undo [`Self::replace_modules`]: drop the new files, move the ones from `backup` back, and
    /// record them with `kept_previous` as the rollback target.
    fn restore_modules(
        &self,
        previous: Option<&ModuleSet>,
        failed_set: &ModuleSet,
        backup: &Path,
        kept_previous: Option<ModuleSet>,
    ) -> Result<(), String> {
        let root = self.root().to_path_buf();
        let active = self.modules_dir();
        let prev = backup.to_path_buf();
        for name in failed_set.files.keys() {
            let _ = std::fs::remove_file(active.join(name));
        }
        match previous {
            Some(set) => {
                for name in set.files.keys() {
                    let from = prev.join(name);
                    if from.is_file() {
                        std::fs::rename(&from, active.join(name))
                            .map_err(|e| format!("restore {}: {e}", from.display()))?;
                    }
                }
                save_modules_record(
                    &root,
                    &ModulesRecord {
                        schema_version: RECORDS_SCHEMA_VERSION,
                        active: set.clone(),
                        previous: kept_previous,
                    },
                )
            }
            None => {
                // Remove both the active record and its `.last-good` backup copy so a failed
                // first install never resurrects from backup (A:M4.2).
                records::remove_modules_record(&root)
            }
        }
    }

    fn installer_ref(entry: &ComponentEntry) -> InstallerRef {
        InstallerRef {
            version: entry.version.clone(),
            file: entry.artifacts[0].file.clone(),
            sha256: entry.artifacts[0].sha256.clone(),
            authenticode_publisher: entry.authenticode_publisher.clone(),
        }
    }

    fn record_installer(
        &self,
        select: fn(&mut records::InstallersRecord) -> &mut InstallerPair,
        new: InstallerRef,
    ) -> Result<(), String> {
        let root = self.root().to_path_buf();
        let mut rec = load_installers_record(&root);
        let pair = select(&mut rec);
        if let Some(cur) = pair.current.take() {
            if cur.version != new.version {
                pair.previous = Some(cur);
            } else {
                pair.current = Some(cur);
            }
        }
        pair.current = Some(new);
        self.deps
            .fs
            .create_dir_all(&root, &components_state_dir(&root))?;
        save_installers_record(&root, &rec)
    }

    /// Run a vetted installer after re-verifying it; returns whether a reboot is required.
    fn run_vetted_installer(
        &self,
        what: &str,
        exe: &Path,
        args: &[String],
        verify: (&Path, &str, Option<&str>),
    ) -> Result<bool, String> {
        self.verify_staged(verify.0, verify.1, verify.2)?;
        let code = self.deps.installer.run(exe, args, INSTALLER_TIMEOUT)?;
        match code {
            0 => Ok(false),
            EXIT_REBOOT_REQUIRED | EXIT_REBOOT_INITIATED => {
                lock(&self.state).pending_reboot = true;
                Ok(true)
            }
            other => Err(format!("{what} exited with code {other}")),
        }
    }

    /// Run a verified PawnIO setup with `-install -silent`; returns whether a reboot is
    /// required. Exit code 183 is explained rather than passed through (see
    /// [`PAWNIO_EXIT_ALREADY_INSTALLED`]); it is expected only when no uninstall entry lists the
    /// installed PawnIO.
    fn run_pawnio_setup(&self, setup: PawnIoSetup) -> Result<bool, String> {
        self.verify_staged(setup.exe, setup.sha256, setup.publisher)?;
        let code = self.deps.installer.run(
            setup.exe,
            &["-install".into(), "-silent".into()],
            INSTALLER_TIMEOUT,
        )?;
        match code {
            0 => Ok(false),
            EXIT_REBOOT_REQUIRED | EXIT_REBOOT_INITIATED => {
                lock(&self.state).pending_reboot = true;
                Ok(true)
            }
            PAWNIO_EXIT_ALREADY_INSTALLED => {
                let installed = self
                    .deps
                    .probe
                    .pawnio_installed_version()
                    .unwrap_or_else(|| "unknown".into());
                Err(format!(
                    "PawnIO setup {} declined because PawnIO {installed} is already \
                     installed (exit code 183). Uninstall PawnIO from Apps & features, then \
                     install it again from this page",
                    setup.version
                ))
            }
            other => Err(format!("PawnIO setup exited with code {other}")),
        }
    }

    /// Run a verified PawnIO setup with `-uninstall -silent`; returns whether a reboot is
    /// required. Verified on 2026-12-18 (hardware-notes): the 2.2.0 setup removes its own version
    /// and an older 2.0.1, exit 0, while a running 2.0.1 driver stays loaded until a restart.
    fn run_pawnio_uninstall(&self, setup: PawnIoSetup) -> Result<bool, String> {
        self.verify_staged(setup.exe, setup.sha256, setup.publisher)?;
        let code = self.deps.installer.run(
            setup.exe,
            &["-uninstall".into(), "-silent".into()],
            INSTALLER_TIMEOUT,
        )?;
        match code {
            0 => Ok(false),
            EXIT_REBOOT_REQUIRED | EXIT_REBOOT_INITIATED => {
                lock(&self.state).pending_reboot = true;
                Ok(true)
            }
            other => Err(format!("PawnIO setup (uninstall) exited with code {other}")),
        }
    }

    /// Replace an installed PawnIO: uninstall it with `uninstaller`, then install with
    /// `installer`. PawnIO setup refuses `-install` while any version is installed (exit code 183,
    /// verified 2026-12-18 with 2.2.0 over 2.0.1), so an update, a repair and a rollback all go
    /// through here. Returns whether a restart is needed. Runs with PawnIO's dependants suspended.
    fn replace_pawnio(
        &self,
        installed: &str,
        uninstaller: PawnIoSetup,
        installer: PawnIoSetup,
    ) -> Result<bool, String> {
        // Verify BOTH setups before removing the working driver (A:M4.1).
        self.verify_staged(uninstaller.exe, uninstaller.sha256, uninstaller.publisher)?;
        self.verify_staged(installer.exe, installer.sha256, installer.publisher)?;
        let old = display_version(installed);
        let new_version = installer.version;
        self.set_phase(InstallPhase::Removing, None);
        let reboot = self.run_pawnio_uninstall(uninstaller)?;
        if let Some(still) = self.deps.probe.pawnio_installed_version() {
            return Err(if reboot {
                format!(
                    "PawnIO {old} is removed after a restart. Restart Windows, then install \
                     PawnIO {new_version} from this page"
                )
            } else {
                format!(
                    "PawnIO setup finished, but PawnIO {} is still installed. Remove it in \
                     Windows Settings > Apps > Installed apps, then install PawnIO {new_version} \
                     from this page",
                    display_version(&still)
                )
            });
        }
        self.set_phase(InstallPhase::Installing, None);
        let install_reboot = self.run_pawnio_setup(installer).map_err(|e| {
            format!(
                "PawnIO {old} was removed, but PawnIO {new_version} didn't install: {e}. \
                     Install it again from this page"
            )
        })?;
        Ok(reboot || install_reboot)
    }

    fn install_pawnio_driver(
        &self,
        entry: &ComponentEntry,
        staged: &Path,
    ) -> Result<String, String> {
        let sha = entry.artifacts[0].sha256.clone();
        let publisher = entry.authenticode_publisher.clone();
        let installed = self.deps.probe.pawnio_installed_version();
        // Never downgrade a newer PawnIO another app installed.
        if let Some(v) = installed
            .as_deref()
            .filter(|v| compare_versions(v, &entry.version).is_gt())
        {
            return Err(format!(
                "PawnIO {} is installed, which is newer than the vetted {}. Millivolt keeps it",
                display_version(v),
                entry.version
            ));
        }
        // Like LibreHardwareMonitor (`MainForm.cs:171-185`), don't re-run setup over the same
        // version when it works. A same-version install that is *not* working is reinstalled as a
        // repair attempt.
        let same_version = installed
            .as_deref()
            .is_some_and(|v| compare_versions(v, &entry.version).is_eq());
        if same_version
            && self.deps.probe.service_running(PAWNIO_SERVICE_NAME)
            && self.deps.dependants.pawnio_device_smoke().is_ok()
        {
            self.verify_staged(staged, &sha, publisher.as_deref())?;
            self.record_installer(|r| &mut r.pawnio_driver, Self::installer_ref(entry))?;
            lock(&self.state)
                .unhealthy
                .remove(&ComponentId::PawnIoDriver);
            return Ok(format!(
                "PawnIO {} is already installed and working",
                entry.version
            ));
        }
        let setup = PawnIoSetup {
            version: &entry.version,
            exe: staged,
            sha256: &sha,
            publisher: publisher.as_deref(),
        };
        self.set_phase(InstallPhase::StoppingDependants, None);
        self.deps.dependants.suspend_pawnio();
        let result = (|| {
            let reboot = match installed.as_deref() {
                // The vetted setup uninstalls an older or the same version (verified with 2.2.0
                // over 2.0.1 and over 2.2.0).
                Some(old) => self.replace_pawnio(old, setup, setup)?,
                None => {
                    self.set_phase(InstallPhase::Installing, None);
                    // Silent switches verified live: `-install -silent` (exit 0; 3010 = restart
                    // needed; 183 = already installed).
                    self.run_pawnio_setup(setup)?
                }
            };
            self.record_installer(|r| &mut r.pawnio_driver, Self::installer_ref(entry))?;
            let done = match installed.as_deref() {
                Some(old) if !same_version => format!(
                    "Updated PawnIO {} to {}",
                    display_version(old),
                    entry.version
                ),
                _ => format!("Installed PawnIO {}", entry.version),
            };
            if reboot {
                return Ok(format!("{done}; restart Windows to finish"));
            }
            self.set_phase(InstallPhase::SmokeTest, None);
            let smoke = if !self.deps.probe.service_running(PAWNIO_SERVICE_NAME) {
                Err("the PawnIO driver service is not running".to_string())
            } else {
                self.deps.dependants.pawnio_device_smoke()
            };
            if let Err(e) = smoke {
                lock(&self.state)
                    .unhealthy
                    .insert(ComponentId::PawnIoDriver, e.clone());
                return Err(format!(
                    "PawnIO {} installed but failed its check: {e}",
                    entry.version
                ));
            }
            Ok(done)
        })();
        self.deps.dependants.resume_pawnio();
        result
    }

    fn install_presentmon(&self, entry: &ComponentEntry, staged: &Path) -> Result<String, String> {
        let sha = entry.artifacts[0].sha256.clone();
        let publisher = entry.authenticode_publisher.clone();
        // Skip re-running the MSI when the vetted (or newer) version is already installed and healthy (OPS-13).
        if let Some(installed) = self.deps.probe.presentmon_installed()
            && compare_versions(&installed.version, &entry.version) != std::cmp::Ordering::Less
            && self.presentmon_health().is_ok()
        {
            self.record_installer(|r| &mut r.presentmon_service, Self::installer_ref(entry))?;
            return Ok(format!(
                "PresentMon {} is already installed and running",
                installed.version
            ));
        }
        self.set_phase(InstallPhase::Installing, None);
        // Silent install verified live (`/i <msi> /qn /norestart`, exit 0). The MSI stops/restarts PresentMonSharedService itself; the
        // desktop pauses its PresentMon client while this runs and otherwise reconnects with backoff.
        let reboot = self.run_vetted_installer(
            "PresentMon installer",
            Path::new(MSIEXEC),
            &[
                "/i".into(),
                staged.display().to_string(),
                "/qn".into(),
                "/norestart".into(),
            ],
            (staged, &sha, publisher.as_deref()),
        )?;
        self.record_installer(|r| &mut r.presentmon_service, Self::installer_ref(entry))?;
        if reboot {
            return Ok(format!(
                "Installed PresentMon {}; restart Windows to finish",
                entry.version
            ));
        }
        self.set_phase(InstallPhase::SmokeTest, None);
        if let Err(e) = self.presentmon_health() {
            lock(&self.state)
                .unhealthy
                .insert(ComponentId::PresentMonService, e.clone());
            return Err(format!(
                "PresentMon {} installed but failed its check: {e}",
                entry.version
            ));
        }
        Ok(format!("Installed PresentMon {}", entry.version))
    }

    fn presentmon_health(&self) -> Result<(), String> {
        if !self.deps.probe.service_running(PRESENTMON_SERVICE_NAME) {
            return Err("PresentMonSharedService is not running".into());
        }
        if !self.deps.probe.presentmon_middleware_present() {
            return Err("PresentMonAPI2.dll is missing".into());
        }
        Ok(())
    }

    fn stage_app(&self, entry: &ComponentEntry, staged: &Path) -> Result<String, String> {
        if compare_versions(&entry.version, &self.cfg.running_version).is_le() {
            return Err(format!(
                "Millivolt v{} is not newer than the running v{}",
                entry.version, self.cfg.running_version
            ));
        }
        self.set_phase(InstallPhase::Finalizing, None);
        let root = self.root().to_path_buf();
        let mut rec = load_installers_record(&root);
        rec.millivolt_app = Some(Self::installer_ref(entry));
        self.deps
            .fs
            .create_dir_all(&root, &components_state_dir(&root))?;
        save_installers_record(&root, &rec)?;
        info!(path = %staged.display(), "staged Millivolt installer for the desktop app");
        Ok(format!("Millivolt v{} is ready to install", entry.version))
    }

    // -----------------------------------------------------------------------
    // Rollback
    // -----------------------------------------------------------------------

    fn do_rollback(&self, id: ComponentId) -> Result<String, String> {
        self.ensure_storage_healthy()?;
        self.set_phase(InstallPhase::RollingBack, None);
        let result = match id {
            ComponentId::SimpleNvidiaUndervolt => self.rollback_tuner(),
            ComponentId::PawnIoModules => self.rollback_modules(),
            ComponentId::PawnIoDriver => self.rollback_pawnio_driver(),
            ComponentId::PresentMonService => self.rollback_presentmon(),
            ComponentId::MillivoltApp | ComponentId::StreamDeckPlugin => {
                Err(format!("{} cannot be rolled back here", id.display_name()))
            }
        };
        if result.is_ok() {
            lock(&self.state).unhealthy.remove(&id);
        }
        result
    }

    fn rollback_tuner(&self) -> Result<String, String> {
        let root = self.root().to_path_buf();
        let record = load_active_record(&root)?
            .ok_or_else(|| "no previous simple-nvidia-undervolt version is kept".to_string())?;
        let previous = record
            .previous
            .clone()
            .ok_or_else(|| "no previous simple-nvidia-undervolt version is kept".to_string())?;
        let exe = tuner_exe_path(&root, &previous.version);
        self.set_phase(InstallPhase::SmokeTest, None);
        self.deps
            .tuner_smoke
            .smoke(&exe, &previous.sha256)
            .map_err(|e| {
                format!(
                    "previous version {} failed its check: {e}",
                    previous.version
                )
            })?;
        self.set_phase(InstallPhase::Finalizing, None);
        let swapped = ActiveTunerRecord {
            schema_version: record.schema_version,
            active: previous.clone(),
            previous: Some(record.active),
        };
        with_tuner_exec_lock(|| save_tuner_record(&root, &swapped))?;
        Ok(format!(
            "Rolled back simple-nvidia-undervolt to {}",
            previous.version
        ))
    }

    fn rollback_modules(&self) -> Result<String, String> {
        let root = self.root().to_path_buf();
        let record = load_modules_record(&root)
            .ok_or_else(|| "no previous PawnIO modules are kept".to_string())?;
        let previous = record
            .previous
            .clone()
            .filter(|p| p.version != record.active.version)
            .ok_or_else(|| "no previous PawnIO modules are kept".to_string())?;
        let active = self.modules_dir();
        let prev = self.previous_modules_dir();
        for (name, sha) in &previous.files {
            if sha256_file(&prev.join(name)).ok().as_deref() != Some(sha.as_str()) {
                return Err(format!("kept module {name} is missing or modified"));
            }
        }
        let swap = root.join("pawnio-modules-swap");
        let _ = std::fs::remove_dir_all(&swap);
        self.deps.fs.create_dir_all(&root, &swap)?;
        self.set_phase(InstallPhase::StoppingDependants, None);
        self.deps.dependants.suspend_pawnio();
        let moved = (|| -> Result<(), String> {
            let mut moved_to_swap: Vec<String> = Vec::new();
            let mut moved_to_active: Vec<String> = Vec::new();
            let undo = |moved_to_active: &[String], moved_to_swap: &[String]| {
                for name in moved_to_active {
                    let _ = std::fs::rename(active.join(name), prev.join(name));
                }
                for name in moved_to_swap {
                    let _ = std::fs::rename(swap.join(name), active.join(name));
                }
            };
            for name in record.active.files.keys() {
                let from = active.join(name);
                if from.is_file() {
                    if let Err(e) = std::fs::rename(&from, swap.join(name)) {
                        undo(&moved_to_active, &moved_to_swap);
                        return Err(e.to_string());
                    }
                    moved_to_swap.push(name.clone());
                }
            }
            for name in previous.files.keys() {
                if let Err(e) = std::fs::rename(prev.join(name), active.join(name)) {
                    undo(&moved_to_active, &moved_to_swap);
                    return Err(e.to_string());
                }
                moved_to_active.push(name.clone());
            }
            for name in record.active.files.keys() {
                let from = swap.join(name);
                if from.is_file()
                    && let Err(e) = std::fs::rename(&from, prev.join(name))
                {
                    // Restore any files already moved to prev back into swap, then undo.
                    for moved_name in record.active.files.keys() {
                        if prev.join(moved_name).is_file() && !swap.join(moved_name).is_file() {
                            let _ = std::fs::rename(prev.join(moved_name), swap.join(moved_name));
                        }
                    }
                    undo(&moved_to_active, &moved_to_swap);
                    return Err(e.to_string());
                }
            }
            if let Err(e) = save_modules_record(
                &root,
                &ModulesRecord {
                    schema_version: RECORDS_SCHEMA_VERSION,
                    active: previous.clone(),
                    previous: Some(record.active.clone()),
                },
            ) {
                for name in record.active.files.keys() {
                    if prev.join(name).is_file() {
                        let _ = std::fs::rename(prev.join(name), swap.join(name));
                    }
                }
                undo(&moved_to_active, &moved_to_swap);
                return Err(e);
            }
            Ok(())
        })();
        self.deps.dependants.resume_pawnio();
        let _ = std::fs::remove_dir_all(&swap);
        moved?;
        self.set_phase(InstallPhase::SmokeTest, None);
        self.deps.dependants.pawnio_sensor_smoke().map_err(|e| {
            format!(
                "rolled back to {} but the check failed: {e}",
                previous.version
            )
        })?;
        Ok(format!(
            "Rolled back PawnIO modules to {}",
            previous.version
        ))
    }

    fn previous_installer(
        &self,
        id: ComponentId,
        select: fn(&records::InstallersRecord) -> &InstallerPair,
    ) -> Result<(InstallerRef, PathBuf), String> {
        let rec = load_installers_record(self.root());
        let prev = select(&rec)
            .previous
            .clone()
            .ok_or_else(|| format!("no previous {} installer is kept", id.display_name()))?;
        let path = self.staging_dir(id, &prev.version).join(&prev.file);
        Ok((prev, path))
    }

    fn swap_installer_record(
        &self,
        select: fn(&mut records::InstallersRecord) -> &mut InstallerPair,
    ) -> Result<(), String> {
        let root = self.root().to_path_buf();
        let mut rec = load_installers_record(&root);
        let pair = select(&mut rec);
        std::mem::swap(&mut pair.current, &mut pair.previous);
        save_installers_record(&root, &rec)
    }

    fn rollback_pawnio_driver(&self) -> Result<String, String> {
        let (prev, path) =
            self.previous_installer(ComponentId::PawnIoDriver, |r| &r.pawnio_driver)?;
        self.set_phase(InstallPhase::StoppingDependants, None);
        self.deps.dependants.suspend_pawnio();
        let result = (|| {
            let prev_setup = PawnIoSetup {
                version: &prev.version,
                exe: &path,
                sha256: &prev.sha256,
                publisher: prev.authenticode_publisher.as_deref(),
            };
            let reboot = match self.deps.probe.pawnio_installed_version() {
                // Setup refuses `-install` over any installed version (exit code 183), so the
                // installed version's own vetted setup removes it first.
                Some(installed) => {
                    let (exe, sha256, publisher) = self.pawnio_uninstaller(&installed)?;
                    let uninstaller = PawnIoSetup {
                        version: &installed,
                        exe: &exe,
                        sha256: &sha256,
                        publisher: publisher.as_deref(),
                    };
                    self.replace_pawnio(&installed, uninstaller, prev_setup)?
                }
                None => {
                    self.set_phase(InstallPhase::Installing, None);
                    self.run_pawnio_setup(prev_setup)?
                }
            };
            // Check the outcome: the version the setup left installed.
            let installed = self.deps.probe.pawnio_installed_version();
            if !reboot
                && installed
                    .as_deref()
                    .is_none_or(|v| compare_versions(v, &prev.version).is_ne())
            {
                return Err(format!(
                    "PawnIO setup {} did not replace the installed version ({}); uninstall PawnIO \
                     from Apps & features, then install it again from this page",
                    prev.version,
                    installed.unwrap_or_else(|| "none".into())
                ));
            }
            self.swap_installer_record(|r| &mut r.pawnio_driver)?;
            Ok(format!("Rolled back PawnIO to {}", prev.version))
        })();
        self.deps.dependants.resume_pawnio();
        result
    }

    fn rollback_presentmon(&self) -> Result<String, String> {
        let (prev, path) =
            self.previous_installer(ComponentId::PresentMonService, |r| &r.presentmon_service)?;
        self.verify_staged(&path, &prev.sha256, prev.authenticode_publisher.as_deref())?;
        // The PresentMon MSI refuses in-place downgrades (`AllowDowngrades="no"`,
        // PresentMon.wxs:25-28), so remove the installed product first.
        let mut reboot = false;
        if let Some(installed) = self.deps.probe.presentmon_installed() {
            if !is_msi_product_code(&installed.product_code) {
                return Err(format!(
                    "unexpected PresentMon product code '{}'",
                    installed.product_code
                ));
            }
            self.set_phase(InstallPhase::Installing, None);
            let code = self.deps.installer.run(
                Path::new(MSIEXEC),
                &[
                    "/x".into(),
                    installed.product_code,
                    "/qn".into(),
                    "/norestart".into(),
                ],
                INSTALLER_TIMEOUT,
            )?;
            if code == 1618 {
                return Err(
                    "Another Windows installer is already running. Wait for it to finish, then try again."
                        .into(),
                );
            }
            if !matches!(code, 0 | EXIT_UNKNOWN_PRODUCT | EXIT_REBOOT_REQUIRED) {
                return Err(format!("PresentMon uninstall exited with code {code}"));
            }
            if code == EXIT_REBOOT_REQUIRED {
                lock(&self.state).pending_reboot = true;
                reboot = true;
            }
        }
        reboot |= self.run_vetted_installer(
            "PresentMon installer",
            Path::new(MSIEXEC),
            &[
                "/i".into(),
                path.display().to_string(),
                "/qn".into(),
                "/norestart".into(),
            ],
            (&path, &prev.sha256, prev.authenticode_publisher.as_deref()),
        )?;
        self.swap_installer_record(|r| &mut r.presentmon_service)?;
        if reboot {
            return Ok(format!(
                "Rolled back PresentMon to {}; restart Windows to finish",
                prev.version
            ));
        }
        self.set_phase(InstallPhase::SmokeTest, None);
        if let Err(e) = self.presentmon_health() {
            lock(&self.state)
                .unhealthy
                .insert(ComponentId::PresentMonService, e.clone());
            return Err(format!(
                "PresentMon {} rolled back but failed its check: {e}",
                prev.version
            ));
        }
        Ok(format!("Rolled back PresentMon to {}", prev.version))
    }

    // -----------------------------------------------------------------------
    // Remove
    // -----------------------------------------------------------------------

    /// Uninstall an optional component. Only vetted binaries run as SYSTEM: the PawnIO driver
    /// is removed by the hash-checked PawnIO setup of the installed version (never the
    /// uninstaller path in the registry), PresentMon by Windows Installer with its product code.
    fn do_remove(&self, id: ComponentId) -> Result<String, String> {
        self.ensure_storage_healthy()?;
        self.set_phase(InstallPhase::Removing, None);
        let result = match id {
            ComponentId::PawnIoModules => self.remove_modules(),
            ComponentId::PawnIoDriver => self.remove_pawnio_driver(),
            ComponentId::PresentMonService => self.remove_presentmon(),
            other => Err(format!("{} can't be removed here", other.display_name())),
        };
        if result.is_ok() {
            lock(&self.state).unhealthy.remove(&id);
            if matches!(id, ComponentId::PawnIoDriver | ComponentId::PawnIoModules) {
                self.set_cpu_sensors_pending(None);
            }
        }
        result
    }

    /// Delete the active and kept module sets and their record. The `pawnio-modules\` folder
    /// itself stays (protected storage layout); the CPU sensors fall back to Windows counters.
    fn remove_modules(&self) -> Result<String, String> {
        let root = self.root().to_path_buf();
        let version = self.current_module_set().map(|s| s.version);
        self.set_phase(InstallPhase::StoppingDependants, None);
        self.deps.dependants.suspend_pawnio();
        let removed = (|| -> Result<(), String> {
            self.set_phase(InstallPhase::Removing, None);
            let dir = self.modules_dir();
            if dir.is_dir() {
                for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())? {
                    let path = entry.map_err(|e| e.to_string())?.path();
                    if path.is_file() {
                        std::fs::remove_file(&path)
                            .map_err(|e| format!("could not delete {}: {e}", path.display()))?;
                    }
                }
            }
            for extra in [
                self.previous_modules_dir(),
                root.join("pawnio-modules-swap"),
                root.join("pawnio-modules-reinstall"),
            ] {
                if extra.exists() {
                    std::fs::remove_dir_all(&extra)
                        .map_err(|e| format!("could not delete {}: {e}", extra.display()))?;
                }
            }
            records::remove_modules_record(&root)
        })();
        self.deps.dependants.resume_pawnio();
        removed?;
        Ok(match version {
            Some(v) => format!("Removed PawnIO modules {v}"),
            None => "Removed PawnIO modules".into(),
        })
    }

    /// A vetted PawnIO setup of exactly the installed version: a kept download if there is one,
    /// else the manifest's entry when it vets that version. PawnIO's registered uninstaller is a
    /// copy of the same signed setup, so this is the same program, checked first.
    fn pawnio_uninstaller(
        &self,
        installed: &str,
    ) -> Result<(PathBuf, String, Option<String>), String> {
        let rec = load_installers_record(self.root());
        let kept = [rec.pawnio_driver.current, rec.pawnio_driver.previous]
            .into_iter()
            .flatten()
            .filter(|r| compare_versions(&r.version, installed).is_eq())
            .map(|r| {
                let path = self
                    .staging_dir(ComponentId::PawnIoDriver, &r.version)
                    .join(&r.file);
                (path, r.sha256, r.authenticode_publisher)
            })
            .find(|(path, sha, _)| sha256_file(path).is_ok_and(|h| h == *sha));
        if let Some(found) = kept {
            return Ok(found);
        }
        let entry = self
            .vetted_entry(ComponentId::PawnIoDriver)
            .ok()
            .filter(|e| compare_versions(&e.version, installed).is_eq())
            .ok_or_else(|| {
                format!(
                    "Millivolt has no vetted PawnIO setup for the installed version {installed}. \
                     Remove PawnIO in Windows Settings > Apps > Installed apps"
                )
            })?;
        let path = self.stage_artifact(ComponentId::PawnIoDriver, &entry)?;
        let artifact = &entry.artifacts[0];
        Ok((
            path,
            artifact.sha256.clone(),
            entry.authenticode_publisher.clone(),
        ))
    }

    fn remove_pawnio_driver(&self) -> Result<String, String> {
        let installed = self
            .deps
            .probe
            .pawnio_installed_version()
            .ok_or_else(|| "PawnIO is not installed".to_string())?;
        let (setup, sha, publisher) = self.pawnio_uninstaller(&installed)?;
        // The modules are useless without the driver: remove them first.
        if self.current_module_set().is_some() {
            self.remove_modules()?;
        }
        self.set_phase(InstallPhase::StoppingDependants, None);
        self.deps.dependants.suspend_pawnio();
        let result = (|| {
            self.set_phase(InstallPhase::Removing, None);
            let reboot = self.run_pawnio_uninstall(PawnIoSetup {
                version: &installed,
                exe: &setup,
                sha256: &sha,
                publisher: publisher.as_deref(),
            })?;
            if !reboot && let Some(still) = self.deps.probe.pawnio_installed_version() {
                return Err(format!(
                    "PawnIO setup finished, but PawnIO {still} is still installed. Remove it in \
                     Windows Settings > Apps > Installed apps"
                ));
            }
            // Nothing is left to roll back to.
            self.clear_installer_record(|r| &mut r.pawnio_driver)?;
            let shown = display_version(&installed);
            Ok(if reboot {
                format!("Removed PawnIO {shown}; restart Windows to finish")
            } else {
                format!("Removed PawnIO {shown}")
            })
        })();
        self.deps.dependants.resume_pawnio();
        result
    }

    fn remove_presentmon(&self) -> Result<String, String> {
        let installed = self
            .deps
            .probe
            .presentmon_installed()
            .ok_or_else(|| "PresentMon is not installed".to_string())?;
        if !is_msi_product_code(&installed.product_code) {
            return Err(format!(
                "unexpected PresentMon product code '{}'",
                installed.product_code
            ));
        }
        let code = self.deps.installer.run(
            Path::new(MSIEXEC),
            &[
                "/x".into(),
                installed.product_code,
                "/qn".into(),
                "/norestart".into(),
            ],
            INSTALLER_TIMEOUT,
        )?;
        let reboot = match code {
            0 | EXIT_UNKNOWN_PRODUCT => false,
            EXIT_REBOOT_REQUIRED | EXIT_REBOOT_INITIATED => {
                lock(&self.state).pending_reboot = true;
                true
            }
            other => return Err(format!("PresentMon uninstall exited with code {other}")),
        };
        self.clear_installer_record(|r| &mut r.presentmon_service)?;
        let shown = display_version(&installed.version);
        Ok(if reboot {
            format!("Removed PresentMon {shown}; restart Windows to finish")
        } else {
            format!("Removed PresentMon {shown}")
        })
    }

    fn clear_installer_record(
        &self,
        select: fn(&mut records::InstallersRecord) -> &mut InstallerPair,
    ) -> Result<(), String> {
        let root = self.root().to_path_buf();
        let mut rec = load_installers_record(&root);
        let pair = select(&mut rec);
        if *pair == InstallerPair::default() {
            return Ok(());
        }
        *pair = InstallerPair::default();
        save_installers_record(&root, &rec)
    }

    // -----------------------------------------------------------------------
    // Status
    // -----------------------------------------------------------------------

    fn tuner_health(&self) -> (Option<String>, Option<String>) {
        let root = self.root();
        match load_active_record(root) {
            Ok(Some(record)) => {
                let exe = tuner_exe_path(root, &record.active.version);
                if !exe.is_file() {
                    return (
                        Some(record.active.version),
                        Some("Tuner executable is missing".into()),
                    );
                }
                if verify_sha256_only(&exe, &record.active.sha256).is_err() {
                    return (
                        Some(record.active.version),
                        Some("Tuner executable failed integrity check".into()),
                    );
                }
                (Some(record.active.version), None)
            }
            Ok(None) => {
                let exe = tuner_exe_path(root, PINNED_TUNER_VERSION);
                if !exe.is_file() {
                    return (None, None);
                }
                if verify_sha256_only(&exe, PINNED_TUNER_SHA256).is_err() {
                    return (
                        Some(PINNED_TUNER_VERSION.to_string()),
                        Some("Tuner executable failed integrity check".into()),
                    );
                }
                (Some(PINNED_TUNER_VERSION.to_string()), None)
            }
            Err(e) => {
                let fallback = resolve_active_tuner(root);
                let installed = verify_sha256_only(&fallback.exe, &fallback.sha256)
                    .ok()
                    .map(|()| fallback.version);
                (installed, Some(format!("Tuner record is invalid: {e}")))
            }
        }
    }

    fn modules_health(&self) -> Option<String> {
        let rec = load_modules_record(self.root())?;
        let dir = self.modules_dir();
        for (file, expected_sha) in &rec.active.files {
            let path = dir.join(file);
            if !path.is_file() {
                return Some(format!("PawnIO module '{file}' is missing"));
            }
            if !sha256_file(&path).is_ok_and(|h| h.eq_ignore_ascii_case(expected_sha)) {
                return Some(format!("PawnIO module '{file}' failed integrity check"));
            }
        }
        None
    }

    fn installed_version(&self, id: ComponentId) -> Option<String> {
        match id {
            ComponentId::MillivoltApp => Some(self.cfg.running_version.clone()),
            ComponentId::SimpleNvidiaUndervolt => self.tuner_health().0,
            ComponentId::PawnIoDriver => self.deps.probe.pawnio_installed_version(),
            ComponentId::PawnIoModules => self.current_module_set().map(|s| s.version),
            ComponentId::PresentMonService => {
                self.deps.probe.presentmon_installed().map(|p| p.version)
            }
            ComponentId::StreamDeckPlugin => None,
        }
    }

    fn rollback_version(&self, id: ComponentId) -> Option<String> {
        let root = self.root();
        match id {
            ComponentId::SimpleNvidiaUndervolt => load_active_record(root)
                .ok()
                .flatten()
                .and_then(|r| r.previous)
                .filter(|p| {
                    verify_sha256_only(&tuner_exe_path(root, &p.version), &p.sha256).is_ok()
                })
                .map(|p| p.version),
            // A record written before same-version reinstalls were handled can name the active
            // version as its own previous one; that is not a rollback.
            ComponentId::PawnIoModules => load_modules_record(root)
                .and_then(|r| r.previous.filter(|p| p.version != r.active.version))
                .map(|p| p.version),
            ComponentId::PawnIoDriver => load_installers_record(root)
                .pawnio_driver
                .previous
                .map(|p| p.version),
            ComponentId::PresentMonService => load_installers_record(root)
                .presentmon_service
                .previous
                .map(|p| p.version),
            ComponentId::MillivoltApp | ComponentId::StreamDeckPlugin => None,
        }
    }

    fn staged_app(&self) -> Option<StagedAppInstaller> {
        let rec = load_installers_record(self.root());
        let app = rec.millivolt_app?;
        if compare_versions(&app.version, &self.cfg.running_version).is_le() {
            return None;
        }
        let path = self
            .staging_dir(ComponentId::MillivoltApp, &app.version)
            .join(&app.file);
        path.is_file().then(|| StagedAppInstaller {
            version: app.version,
            path: path.display().to_string(),
            sha256: app.sha256,
            authenticode_publisher: app.authenticode_publisher,
        })
    }

    fn overview(&self) -> ComponentsOverview {
        let (auto_update, last_checked_unix_s, cpu_sensors_after_restart) = {
            let st = lock(&self.state);
            (
                st.settings.auto_update,
                st.last_checked_unix_s,
                st.cpu_sensors_pending.is_some(),
            )
        };
        let (manifest, summary, manifest_error, activity, last_outcome, pending_reboot, unhealthy) = {
            let st = lock(&self.state);
            (
                st.accepted.as_ref().map(|a| a.manifest.clone()),
                st.accepted.as_ref().map(|a| ManifestSummary {
                    manifest_version: a.manifest.manifest_version,
                    published_at: a.manifest.published_at.clone(),
                    source: a.source,
                    signing_key_is_dev: self.cfg.key_is_dev,
                }),
                st.manifest_error.clone(),
                st.activity.clone(),
                st.last_outcome.clone(),
                st.pending_reboot,
                st.unhealthy.clone(),
            )
        };
        let components = ComponentId::ALL
            .into_iter()
            .map(|id| {
                let (installed, file_unhealthy) = match id {
                    ComponentId::SimpleNvidiaUndervolt => self.tuner_health(),
                    ComponentId::PawnIoModules => {
                        (self.installed_version(id), self.modules_health())
                    }
                    _ => (self.installed_version(id), None),
                };
                let entry = manifest.as_ref().and_then(|m| m.entry(id));
                let mut state = derive_component_state(
                    id,
                    installed.as_deref(),
                    entry,
                    manifest.as_ref(),
                    &self.cfg.running_version,
                );
                if let Some(reason) = unhealthy.get(&id) {
                    state = ComponentState::Unhealthy {
                        reason: reason.clone(),
                    };
                } else if let Some(reason) = file_unhealthy {
                    state = ComponentState::Unhealthy { reason };
                } else if id == ComponentId::PresentMonService
                    && installed.is_some()
                    && !self.deps.probe.service_running(PRESENTMON_SERVICE_NAME)
                {
                    state = ComponentState::Unhealthy {
                        reason: "PresentMonSharedService is not running".into(),
                    };
                }
                ComponentStatus {
                    id,
                    vetted_version: entry.map(|e| e.version.clone()),
                    download_bytes: entry.and_then(|e| e.artifacts.first()).map(|a| a.size),
                    rollback_version: self.rollback_version(id),
                    installed_version: installed,
                    state,
                }
            })
            .collect();
        ComponentsOverview {
            service_version: self.cfg.running_version.clone(),
            manifest: summary,
            manifest_error,
            components,
            activity,
            last_outcome,
            pending_reboot,
            staged_app_installer: self.staged_app(),
            auto_update,
            last_checked_unix_s,
            cpu_sensors_after_restart,
        }
    }
}

/// `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` (hex digits and dashes only).
fn is_msi_product_code(code: &str) -> bool {
    let b = code.as_bytes();
    b.len() == 38
        && b[0] == b'{'
        && b[37] == b'}'
        && b[1..37].iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Copy via a flushed temp file in the destination directory, then rename over `dest`.
pub fn copy_atomic(src: &Path, dest: &Path) -> Result<(), String> {
    let tmp = dest.with_extension("tmp-copy");
    let copy_and_sync = (|| -> std::io::Result<()> {
        let mut input = std::fs::File::open(src)?;
        let mut output = std::fs::File::create(&tmp)?;
        std::io::copy(&mut input, &mut output)?;
        output.sync_all()?;
        Ok(())
    })();
    if let Err(e) = copy_and_sync {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("copy to {}: {e}", tmp.display()));
    }
    std::fs::rename(&tmp, dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("replace {}: {e}", dest.display())
    })
}

/// Placeholder used before a real manager is attached (and by tests that don't need one).
pub struct NoComponentManager;

impl ComponentManager for NoComponentManager {
    fn overview(&self) -> ComponentsOverview {
        ComponentsOverview {
            service_version: env!("CARGO_PKG_VERSION").to_string(),
            manifest: None,
            manifest_error: Some("Component Manager is not available in this mode".into()),
            components: Vec::new(),
            activity: None,
            last_outcome: None,
            pending_reboot: false,
            staged_app_installer: None,
            auto_update: false,
            last_checked_unix_s: None,
            cpu_sensors_after_restart: false,
        }
    }
    fn activity(&self) -> Option<ComponentActivity> {
        None
    }
    fn pending_reboot(&self) -> bool {
        false
    }
    fn start_install(&self, _: ComponentId) -> Result<(), ServiceError> {
        Err(failed("Component Manager is not available in this mode"))
    }
    fn start_rollback(&self, _: ComponentId) -> Result<(), ServiceError> {
        Err(failed("Component Manager is not available in this mode"))
    }
    fn start_remove(&self, _: ComponentId) -> Result<(), ServiceError> {
        Err(failed("Component Manager is not available in this mode"))
    }
    fn start_install_cpu_sensors(&self) -> Result<(), ServiceError> {
        Err(failed("Component Manager is not available in this mode"))
    }
    fn start_refresh_manifest(&self) -> Result<(), ServiceError> {
        Err(failed("Component Manager is not available in this mode"))
    }
    fn set_auto_update(&self, _: bool) -> Result<(), ServiceError> {
        Err(failed("Component Manager is not available in this mode"))
    }
    fn check_if_due(&self) -> bool {
        false
    }
    fn resume_pending_install(&self) -> bool {
        false
    }
}

/// Exposed for the installer helper and tests.
pub fn tuner_exe_file_name() -> &'static str {
    TUNER_EXE_NAME
}

#[cfg(test)]
mod tests;
