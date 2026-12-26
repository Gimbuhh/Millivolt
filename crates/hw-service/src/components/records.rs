//! Persisted Component Manager records in `state\components\` (SYSTEM-only, schema-versioned,
//! written atomically). Every hash stored here was copied from a signature-verified manifest at
//! install time; launches and module loads re-check files against these hashes, so a record
//! restored from its copy (`StateFile`) can never make the service run anything else.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use millivolt_shared::{
    FileRecovery, ManifestSource, ParseError, StateFile, StateFileKind, parse_versioned,
    validate_file_name, validate_sha256, validate_version,
};
use millivolt_tuner::{ActiveTunerRecord, active_record_path};
use serde::{Deserialize, Serialize};

pub const RECORDS_SCHEMA_VERSION: u32 = 1;

pub fn components_state_dir(storage_root: &Path) -> PathBuf {
    storage_root.join("state").join("components")
}

pub fn accepted_manifest_path(storage_root: &Path) -> PathBuf {
    components_state_dir(storage_root).join("manifest.json")
}

pub fn accepted_signature_path(storage_root: &Path) -> PathBuf {
    components_state_dir(storage_root).join("manifest.json.minisig")
}

pub fn manifest_meta_path(storage_root: &Path) -> PathBuf {
    components_state_dir(storage_root).join("manifest-meta.json")
}

pub fn modules_record_path(storage_root: &Path) -> PathBuf {
    components_state_dir(storage_root).join("pawnio-modules-active.json")
}

pub fn settings_path(storage_root: &Path) -> PathBuf {
    components_state_dir(storage_root).join("settings.json")
}

/// User settings of the Component Manager.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentSettings {
    pub schema_version: u32,
    /// Install vetted tuner / PawnIO-module updates without a click (default on).
    pub auto_update: bool,
    /// Versions the user rolled back from: automatic updates leave them alone until a newer
    /// version is vetted or the user installs one by hand.
    #[serde(default)]
    pub declined: Vec<DeclinedVersion>,
}

/// A vetted version the user rolled back from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclinedVersion {
    pub component: millivolt_shared::ComponentId,
    pub version: String,
}

impl ComponentSettings {
    pub fn is_declined(&self, component: millivolt_shared::ComponentId, version: &str) -> bool {
        self.declined
            .iter()
            .any(|d| d.component == component && d.version == version)
    }
}

impl Default for ComponentSettings {
    fn default() -> Self {
        Self {
            schema_version: RECORDS_SCHEMA_VERSION,
            auto_update: true,
            declined: Vec::new(),
        }
    }
}

fn settings_file(storage_root: &Path) -> StateFile<ComponentSettings> {
    StateFile::new(settings_path(storage_root), |raw| {
        parse_versioned(raw, RECORDS_SCHEMA_VERSION)
    })
}

/// Saved settings, or the defaults when none exist. When neither the file nor its copy can be
/// read, automatic updates are off: the user may have turned them off, and then nothing may
/// contact GitHub.
pub fn load_settings(storage_root: &Path) -> (ComponentSettings, Option<FileRecovery>) {
    let (settings, recovery) = settings_file(storage_root)
        .load()
        .split(StateFileKind::UpdateSettings);
    let lost = settings.is_none() && recovery.is_some();
    let settings = settings.unwrap_or_else(|| ComponentSettings {
        auto_update: !lost,
        ..ComponentSettings::default()
    });
    if lost && let Err(e) = save_settings(storage_root, &settings) {
        tracing::warn!(error = %e, "couldn't save the component settings");
    }
    (settings, recovery)
}

pub fn save_settings(storage_root: &Path, settings: &ComponentSettings) -> Result<(), String> {
    save(&settings_file(storage_root), settings)
}

pub fn cpu_sensors_pending_path(storage_root: &Path) -> PathBuf {
    components_state_dir(storage_root).join("cpu-sensors-pending.json")
}

/// `cpu-sensors-pending.json`: **Install PawnIO CPU sensors** installed the driver, whose setup
/// asked for a restart; the modules install once the driver works after Windows restarts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CpuSensorsPending {
    pub schema_version: u32,
    /// When Windows started (Unix seconds) in the boot that asked for the restart. The service
    /// waits while it is still the same boot, and gives up if the driver doesn't work after one.
    pub requested_in_boot_unix_s: u64,
}

/// No copy: it would only bring back an install that is already done.
fn cpu_sensors_pending_file(storage_root: &Path) -> StateFile<CpuSensorsPending> {
    StateFile::new(cpu_sensors_pending_path(storage_root), |raw| {
        parse_versioned(raw, RECORDS_SCHEMA_VERSION)
    })
    .without_copy()
}

/// The waiting install, if one is recorded (an unreadable or other-schema file counts as none).
pub fn load_cpu_sensors_pending(storage_root: &Path) -> Option<CpuSensorsPending> {
    cpu_sensors_pending_file(storage_root).load().into_value()
}

/// Record the waiting install (`Some`) or forget it (`None`).
pub fn save_cpu_sensors_pending(
    storage_root: &Path,
    pending: Option<&CpuSensorsPending>,
) -> Result<(), String> {
    let file = cpu_sensors_pending_file(storage_root);
    match pending {
        Some(p) => save(&file, p),
        None => file
            .remove()
            .map_err(|e| format!("remove cpu-sensors-pending.json: {e}")),
    }
}

pub fn installers_record_path(storage_root: &Path) -> PathBuf {
    components_state_dir(storage_root).join("installers.json")
}

/// Where the accepted manifest came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestMeta {
    pub schema_version: u32,
    pub source: ManifestSource,
    /// Highest manifest version ever accepted: the anti-rollback floor. Written after the
    /// manifest pair, so it survives even if a crash leaves the stored pair inconsistent.
    pub highest_accepted_version: u64,
    /// SHA-256 of the accepted manifest body, allowing recovery when the body file is damaged
    /// or missing without weakening rollback protection (CMP-1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_body_sha256: Option<String>,
}

/// One vetted PawnIO modules set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleSet {
    pub version: String,
    /// File name -> lowercase SHA-256.
    pub files: BTreeMap<String, String>,
}

/// `pawnio-modules-active.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModulesRecord {
    pub schema_version: u32,
    pub active: ModuleSet,
    /// Files kept in `pawnio-modules-previous\` for rollback.
    #[serde(default)]
    pub previous: Option<ModuleSet>,
}

/// A downloaded, vetted installer kept in `downloads\`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallerRef {
    pub version: String,
    pub file: String,
    pub sha256: String,
    #[serde(default)]
    pub authenticode_publisher: Option<String>,
}

/// Current and previous installer per installer-based component.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallerPair {
    #[serde(default)]
    pub current: Option<InstallerRef>,
    #[serde(default)]
    pub previous: Option<InstallerRef>,
}

/// `installers.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallersRecord {
    pub schema_version: u32,
    #[serde(default)]
    pub pawnio_driver: InstallerPair,
    #[serde(default)]
    pub presentmon_service: InstallerPair,
    /// Millivolt installer staged for the desktop app.
    #[serde(default)]
    pub millivolt_app: Option<InstallerRef>,
}

impl Default for InstallersRecord {
    fn default() -> Self {
        Self {
            schema_version: RECORDS_SCHEMA_VERSION,
            pawnio_driver: InstallerPair::default(),
            presentmon_service: InstallerPair::default(),
            millivolt_app: None,
        }
    }
}

impl ModuleSet {
    fn validate(&self) -> Result<(), String> {
        validate_version("modules version", &self.version).map_err(|e| e.to_string())?;
        for (name, sha) in &self.files {
            validate_file_name("module file", name).map_err(|e| e.to_string())?;
            validate_sha256("module sha256", sha).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

impl InstallerRef {
    pub(crate) fn validate(&self) -> Result<(), String> {
        validate_version("installer version", &self.version).map_err(|e| e.to_string())?;
        validate_file_name("installer file", &self.file).map_err(|e| e.to_string())?;
        validate_sha256("installer sha256", &self.sha256).map_err(|e| e.to_string())
    }
}

fn save<T: Serialize>(file: &StateFile<T>, value: &T) -> Result<(), String> {
    let data = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    file.save(&data).map_err(|e| format!("save record: {e}"))
}

/// Atomically write bytes, flushed to disk. For the signed manifest pair, whose signature shows
/// any damage.
pub fn write_bytes_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    millivolt_shared::atomic_write_bytes(path, data, true)
        .map_err(|e| format!("write {}: {e}", path.display()))
}

/// `tuner-active.json`. No copy: without a readable record the pinned tuner runs, and a copy
/// could name a version that is no longer there.
pub fn save_tuner_record(storage_root: &Path, rec: &ActiveTunerRecord) -> Result<(), String> {
    let file = StateFile::<ActiveTunerRecord>::new(active_record_path(storage_root), |raw| {
        parse_versioned(raw, millivolt_tuner::ACTIVE_RECORD_SCHEMA_VERSION)
    });
    save(&file.without_copy(), rec)
}

fn parse_modules_record(raw: &[u8]) -> Result<ModulesRecord, ParseError> {
    let rec: ModulesRecord = parse_versioned(raw, RECORDS_SCHEMA_VERSION)?;
    for set in std::iter::once(&rec.active).chain(rec.previous.as_ref()) {
        set.validate().map_err(ParseError::Damaged)?;
    }
    Ok(rec)
}

fn modules_file(storage_root: &Path) -> StateFile<ModulesRecord> {
    StateFile::new(modules_record_path(storage_root), parse_modules_record)
}

/// `None` when no record exists or it is lost; the modules can then be installed again.
pub fn load_modules_record(storage_root: &Path) -> Option<ModulesRecord> {
    modules_file(storage_root).load().into_value()
}

pub fn save_modules_record(storage_root: &Path, rec: &ModulesRecord) -> Result<(), String> {
    save(&modules_file(storage_root), rec)
}

pub fn remove_modules_record(storage_root: &Path) -> Result<(), String> {
    modules_file(storage_root)
        .remove()
        .map_err(|e| format!("remove the modules record: {e}"))
}

fn installers_file(storage_root: &Path) -> StateFile<InstallersRecord> {
    StateFile::new(
        installers_record_path(storage_root),
        parse_installers_record,
    )
}

/// Empty when no record exists or it is lost; an installer is then downloaded again.
pub fn load_installers_record(storage_root: &Path) -> InstallersRecord {
    installers_file(storage_root)
        .load()
        .into_value()
        .unwrap_or_default()
}

fn parse_installers_record(raw: &[u8]) -> Result<InstallersRecord, ParseError> {
    let rec: InstallersRecord = parse_versioned(raw, RECORDS_SCHEMA_VERSION)?;
    for r in [
        &rec.pawnio_driver.current,
        &rec.pawnio_driver.previous,
        &rec.presentmon_service.current,
        &rec.presentmon_service.previous,
        &rec.millivolt_app,
    ]
    .into_iter()
    .flatten()
    {
        r.validate().map_err(ParseError::Damaged)?;
    }
    Ok(rec)
}

pub fn save_installers_record(storage_root: &Path, rec: &InstallersRecord) -> Result<(), String> {
    save(&installers_file(storage_root), rec)
}

fn manifest_meta_file(storage_root: &Path) -> StateFile<ManifestMeta> {
    StateFile::new(manifest_meta_path(storage_root), |raw| {
        parse_versioned(raw, RECORDS_SCHEMA_VERSION)
    })
}

pub fn save_manifest_meta(storage_root: &Path, meta: &ManifestMeta) -> Result<(), String> {
    save(&manifest_meta_file(storage_root), meta)
}

pub fn load_manifest_meta(storage_root: &Path) -> Option<ManifestMeta> {
    manifest_meta_file(storage_root).load().into_value()
}

/// Expected SHA-256 of a PawnIO module from the active record, if one exists.
pub fn vetted_module_sha256(storage_root: &Path, file_name: &str) -> Option<String> {
    load_modules_record(storage_root).and_then(|r| r.active.files.get(file_name).cloned())
}
