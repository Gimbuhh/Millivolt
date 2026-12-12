//! Persisted Component Manager records in `state\components\` (SYSTEM-only, schema-versioned,
//! written atomically). Every hash stored here was copied from a signature-verified manifest at
//! install time; launches and module loads re-check files against these hashes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use millivolt_shared::{ManifestSource, validate_file_name, validate_sha256, validate_version};
use serde::de::DeserializeOwned;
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

/// Saved settings, or the defaults when none (or an unreadable / other-schema file) exist.
pub fn load_settings(storage_root: &Path) -> ComponentSettings {
    load_json::<ComponentSettings>(&settings_path(storage_root))
        .ok()
        .flatten()
        .filter(|s| s.schema_version == RECORDS_SCHEMA_VERSION)
        .unwrap_or_default()
}

pub fn save_settings(storage_root: &Path, settings: &ComponentSettings) -> Result<(), String> {
    write_json_atomic(&settings_path(storage_root), settings)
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

/// The waiting install, if one is recorded (an unreadable or other-schema file counts as none).
pub fn load_cpu_sensors_pending(storage_root: &Path) -> Option<CpuSensorsPending> {
    load_json::<CpuSensorsPending>(&cpu_sensors_pending_path(storage_root))
        .ok()
        .flatten()
        .filter(|p| p.schema_version == RECORDS_SCHEMA_VERSION)
}

/// Record the waiting install (`Some`) or forget it (`None`).
pub fn save_cpu_sensors_pending(
    storage_root: &Path,
    pending: Option<&CpuSensorsPending>,
) -> Result<(), String> {
    let path = cpu_sensors_pending_path(storage_root);
    match pending {
        Some(p) => write_json_atomic(&path, p),
        None => match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("remove {}: {e}", path.display())),
        },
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

fn load_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    serde_json::from_slice(&raw)
        .map(Some)
        .map_err(|e| format!("parse {}: {e}", path.display()))
}

/// Atomically write JSON (temp file + rename in the same directory).
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let data = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    write_bytes_atomic(path, &data)
}

/// Atomically write bytes (temp file + rename in the same directory).
pub fn write_bytes_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no parent", path.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("record");
    let tmp = dir.join(format!("{name}.tmp.{}", std::process::id()));
    std::fs::write(&tmp, data).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("replace {}: {e}", path.display())
    })
}

pub fn load_modules_record(storage_root: &Path) -> Result<Option<ModulesRecord>, String> {
    let rec: Option<ModulesRecord> = load_json(&modules_record_path(storage_root))?;
    if let Some(r) = &rec {
        if r.schema_version != RECORDS_SCHEMA_VERSION {
            return Err(format!(
                "unsupported modules record schema {}",
                r.schema_version
            ));
        }
        r.active.validate()?;
        if let Some(p) = &r.previous {
            p.validate()?;
        }
    }
    Ok(rec)
}

pub fn save_modules_record(storage_root: &Path, rec: &ModulesRecord) -> Result<(), String> {
    write_json_atomic(&modules_record_path(storage_root), rec)
}

pub fn load_installers_record(storage_root: &Path) -> Result<InstallersRecord, String> {
    let rec: Option<InstallersRecord> = load_json(&installers_record_path(storage_root))?;
    let rec = rec.unwrap_or_default();
    if rec.schema_version != RECORDS_SCHEMA_VERSION {
        return Err(format!(
            "unsupported installers record schema {}",
            rec.schema_version
        ));
    }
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
        r.validate()?;
    }
    Ok(rec)
}

pub fn save_installers_record(storage_root: &Path, rec: &InstallersRecord) -> Result<(), String> {
    write_json_atomic(&installers_record_path(storage_root), rec)
}

pub fn save_manifest_meta(storage_root: &Path, meta: &ManifestMeta) -> Result<(), String> {
    write_json_atomic(&manifest_meta_path(storage_root), meta)
}

pub fn load_manifest_meta(storage_root: &Path) -> Option<ManifestMeta> {
    load_json::<ManifestMeta>(&manifest_meta_path(storage_root))
        .ok()
        .flatten()
        .filter(|m| m.schema_version == RECORDS_SCHEMA_VERSION)
}

/// Expected SHA-256 of a PawnIO module from the active record, if one exists.
pub fn vetted_module_sha256(storage_root: &Path, file_name: &str) -> Option<String> {
    load_modules_record(storage_root)
        .ok()
        .flatten()
        .and_then(|r| r.active.files.get(file_name).cloned())
}
