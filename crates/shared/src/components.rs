//! Vetted components manifest and Component Manager status contracts.
//!
//! The manifest is a JSON document signed offline with one of Millivolt's SLH-DSA release keys
//! (minisign 2 format, [`crate::manifest_key`]). `hw-service` installs **only** what a signature-verified manifest lists: the hash
//! published next to an upstream release is never a trust anchor. Installer arguments and
//! destination paths are hardcoded per [`InstallMethod`] in code and are never read from the
//! manifest, so even a validly signed manifest cannot inject command lines.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::types::ComponentId;

/// Only manifest schema this build understands.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
/// Upper bound for a manifest body (it is a few KiB in practice).
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Upper bound for a minisign signature file. An SLH-DSA-SHA2-128s signature (minisign 2) is
/// 7856 bytes, about 10.5 KiB as base64 plus two comment lines; an Ed25519 one is under 1 KiB.
pub const MAX_SIGNATURE_BYTES: usize = 16 * 1024;
/// Upper bound for any single downloaded artifact. The PresentMon MSI is ~162 MiB
/// (`PresentMon-v2.6.1.msi`, 169,701,376 bytes per the GitHub release API, 2026-12-10).
pub const MAX_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;
/// Upper bound for one file extracted from an archive artifact.
pub const MAX_EXTRACTED_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum HTTP redirects followed for one download (each hop is re-checked).
pub const MAX_REDIRECTS: usize = 5;
const MAX_URL_LEN: usize = 2048;
const MAX_ARTIFACTS_PER_ENTRY: usize = 4;
const MAX_EXTRACT_PER_ARTIFACT: usize = 64;

/// Hardcoded download host allowlist. HTTPS on the default port only.
///
/// GitHub release downloads (`github.com/<owner>/<repo>/releases/download/...`) answer with a
/// `302` to `release-assets.githubusercontent.com` (verified 2026-12-10);
/// `objects.githubusercontent.com` is the older redirect target and is kept for compatibility.
pub const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
];

/// How a component is installed. Each [`ComponentId`] accepts exactly one method, and the
/// concrete installer arguments for each method live in `hw-service` code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallMethod {
    /// Single pinned `simple-nvidia-undervolt.exe`, copied to `tuner\<version>\`.
    TunerExecutable,
    /// Official `PawnIO_setup.exe`, run with `-install -silent`.
    PawnIoSetup,
    /// Official `PawnIO.Modules` release zip; only the listed `.bin` files are extracted.
    PawnIoModulesArchive,
    /// Official PresentMon MSI, run with `msiexec /i <msi> /qn /norestart`.
    PresentMonMsi,
    /// Millivolt's own installer; staged by `hw-service`, launched by the desktop app via UAC.
    AppInstaller,
    /// Stream Deck plugin package; installed by the desktop app at user level (coming in 1.1.0).
    StreamDeckPluginPackage,
}

impl ComponentId {
    /// Every component, in display order.
    pub const ALL: [ComponentId; 6] = [
        ComponentId::MillivoltApp,
        ComponentId::SimpleNvidiaUndervolt,
        ComponentId::PresentMonService,
        ComponentId::PawnIoDriver,
        ComponentId::PawnIoModules,
        ComponentId::StreamDeckPlugin,
    ];

    /// The only install method accepted for this component.
    pub fn install_method(self) -> InstallMethod {
        match self {
            ComponentId::SimpleNvidiaUndervolt => InstallMethod::TunerExecutable,
            ComponentId::PawnIoDriver => InstallMethod::PawnIoSetup,
            ComponentId::PawnIoModules => InstallMethod::PawnIoModulesArchive,
            ComponentId::PresentMonService => InstallMethod::PresentMonMsi,
            ComponentId::MillivoltApp => InstallMethod::AppInstaller,
            ComponentId::StreamDeckPlugin => InstallMethod::StreamDeckPluginPackage,
        }
    }

    /// Whether `hw-service` installs this component (the Stream Deck plugin is user-level).
    pub fn service_managed(self) -> bool {
        !matches!(self, ComponentId::StreamDeckPlugin)
    }

    /// Whether the Updates page may offer **Remove**: the optional components only. Millivolt
    /// needs simple-nvidia-undervolt, and removes itself through its own uninstaller.
    pub fn removable(self) -> bool {
        matches!(
            self,
            ComponentId::PawnIoDriver | ComponentId::PawnIoModules | ComponentId::PresentMonService
        )
    }

    /// Short, filesystem-safe identifier used for staging folders and CLI arguments.
    pub fn slug(self) -> &'static str {
        match self {
            ComponentId::SimpleNvidiaUndervolt => "simple-nvidia-undervolt",
            ComponentId::PawnIoDriver => "pawnio-driver",
            ComponentId::PawnIoModules => "pawnio-modules",
            ComponentId::PresentMonService => "presentmon-service",
            ComponentId::MillivoltApp => "millivolt-app",
            ComponentId::StreamDeckPlugin => "streamdeck-plugin",
        }
    }

    /// Parse a [`Self::slug`] (CLI input). Returns `None` for anything else.
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.slug() == slug)
    }

    /// Human-readable name.
    pub fn display_name(self) -> &'static str {
        match self {
            ComponentId::SimpleNvidiaUndervolt => "simple-nvidia-undervolt",
            ComponentId::PawnIoDriver => "PawnIO driver",
            ComponentId::PawnIoModules => "PawnIO modules",
            ComponentId::PresentMonService => "Intel PresentMon Service",
            ComponentId::MillivoltApp => "Millivolt",
            ComponentId::StreamDeckPlugin => "Stream Deck plugin",
        }
    }
}

/// Root of `components-manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentsManifest {
    pub schema_version: u32,
    /// Strictly increasing across published manifests (anti-rollback).
    pub manifest_version: u64,
    /// RFC 3339 publication timestamp (display only).
    pub published_at: String,
    /// Oldest Millivolt version allowed to act on this manifest.
    pub min_millivolt_version: String,
    pub components: Vec<ComponentEntry>,
}

/// One vetted component version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentEntry {
    pub id: ComponentId,
    pub version: String,
    /// Oldest Millivolt version that may install this entry (falls back to the manifest's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_millivolt_version: Option<String>,
    pub install_method: InstallMethod,
    /// Expected Authenticode signer simple name (certificate subject CN), when the upstream signs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authenticode_publisher: Option<String>,
    pub artifacts: Vec<Artifact>,
}

/// One downloadable file of a component version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    /// Local file name the download is stored under (no directories).
    pub file: String,
    pub url: String,
    /// Lowercase hex SHA-256 of the downloaded file.
    pub sha256: String,
    /// Exact size in bytes; downloads stop as soon as they exceed it.
    pub size: u64,
    /// Archive members to extract (archive artifacts only). Anything not listed is ignored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extract: Vec<ExtractedFile>,
}

/// One file extracted from an archive artifact (flat archives only; the name is the member name).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtractedFile {
    pub file: String,
    pub sha256: String,
    pub size: u64,
}

/// Errors from manifest parsing, signature verification, and validation.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("manifest is too large ({size} bytes, max {max})")]
    TooLarge { size: usize, max: usize },
    #[error("invalid manifest public key: {0}")]
    BadPublicKey(String),
    #[error("malformed minisign signature: {0}")]
    BadSignatureFormat(String),
    #[error("manifest signature verification failed: {0}")]
    SignatureInvalid(String),
    #[error("manifest JSON is invalid: {0}")]
    Json(String),
    #[error("unsupported manifest schema_version {found} (expected {expected})")]
    UnsupportedSchema { found: u32, expected: u32 },
    #[error("manifest field '{field}' is invalid: {reason}")]
    Invalid { field: String, reason: String },
    #[error("download URL rejected: {0}")]
    UrlRejected(String),
    #[error(
        "manifest version {candidate} is not newer than the accepted version {current} (rollback refused)"
    )]
    Rollback { current: u64, candidate: u64 },
}

fn invalid(field: impl Into<String>, reason: impl Into<String>) -> ManifestError {
    ManifestError::Invalid {
        field: field.into(),
        reason: reason.into(),
    }
}

/// Verify a minisign signature over the exact manifest bytes with `public_key_b64` (the base64
/// line of a minisign `.pub` file), then parse and validate the manifest.
///
/// Post-quantum SLH-DSA-SHA2-128s keys (minisign 2, `U0…`; what release builds use) and
/// Ed25519 keys (`RW…`) are both understood; a key only accepts signatures of its own algorithm.
/// For Ed25519 only prehashed (`ED`) signatures are accepted; legacy (`Ed`) ones are refused. The
/// signature's key ID must match the key, and the trusted comment is covered by the signature,
/// so tampering with either the body or the comment fails verification.
pub fn verify_signed_manifest(
    manifest_bytes: &[u8],
    signature_text: &str,
    public_key_b64: &str,
) -> Result<ComponentsManifest, ManifestError> {
    if manifest_bytes.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooLarge {
            size: manifest_bytes.len(),
            max: MAX_MANIFEST_BYTES,
        });
    }
    if signature_text.len() > MAX_SIGNATURE_BYTES {
        return Err(ManifestError::TooLarge {
            size: signature_text.len(),
            max: MAX_SIGNATURE_BYTES,
        });
    }
    let public_key = minisign_verify::PublicKey::from_base64(public_key_b64.trim())
        .map_err(|e| ManifestError::BadPublicKey(e.to_string()))?;
    let signature = minisign_verify::Signature::decode(signature_text)
        .map_err(|e| ManifestError::BadSignatureFormat(e.to_string()))?;
    public_key
        .verify(manifest_bytes, &signature, false)
        .map_err(|e| ManifestError::SignatureInvalid(e.to_string()))?;
    parse_manifest(manifest_bytes)
}

/// [`verify_signed_manifest`] against a set of trusted keys (primary + backup, see
/// [`crate::MANIFEST_PUBLIC_KEYS`]): accepted if **any** key verifies the signature.
pub fn verify_signed_manifest_with_any<S: AsRef<str>>(
    manifest_bytes: &[u8],
    signature_text: &str,
    public_keys_b64: &[S],
) -> Result<ComponentsManifest, ManifestError> {
    let mut last_err =
        ManifestError::BadPublicKey("no trusted manifest keys are configured".into());
    for key in public_keys_b64 {
        match verify_signed_manifest(manifest_bytes, signature_text, key.as_ref()) {
            Ok(manifest) => return Ok(manifest),
            // Size and parse errors do not depend on the key; stop at the first one.
            Err(e @ (ManifestError::TooLarge { .. } | ManifestError::BadSignatureFormat(_))) => {
                return Err(e);
            }
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Parse and validate manifest JSON **without** checking a signature. Only for tooling and
/// tests; `hw-service` always goes through [`verify_signed_manifest`].
pub fn parse_manifest(manifest_bytes: &[u8]) -> Result<ComponentsManifest, ManifestError> {
    let manifest: ComponentsManifest =
        serde_json::from_slice(manifest_bytes).map_err(|e| ManifestError::Json(e.to_string()))?;
    manifest.validate()?;
    Ok(manifest)
}

/// Anti-rollback rule: a candidate is accepted only if strictly newer than the accepted one.
pub fn check_manifest_not_rollback(
    current: Option<u64>,
    candidate: u64,
) -> Result<(), ManifestError> {
    match current {
        Some(current) if candidate <= current => {
            Err(ManifestError::Rollback { current, candidate })
        }
        _ => Ok(()),
    }
}

impl ComponentsManifest {
    /// Structural validation of every field (run after JSON parsing).
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(ManifestError::UnsupportedSchema {
                found: self.schema_version,
                expected: MANIFEST_SCHEMA_VERSION,
            });
        }
        if self.manifest_version == 0 {
            return Err(invalid("manifest_version", "must be at least 1"));
        }
        if self.published_at.is_empty()
            || self.published_at.len() > 40
            || !self.published_at.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(invalid("published_at", "must be a short ASCII timestamp"));
        }
        validate_version("min_millivolt_version", &self.min_millivolt_version)?;
        if self.components.len() > ComponentId::ALL.len() {
            return Err(invalid("components", "too many entries"));
        }
        let mut seen = Vec::new();
        for entry in &self.components {
            if seen.contains(&entry.id) {
                return Err(invalid(
                    format!("components.{}", entry.id.slug()),
                    "duplicate component id",
                ));
            }
            seen.push(entry.id);
            entry.validate()?;
        }
        Ok(())
    }

    /// The vetted entry for `id`, if listed.
    pub fn entry(&self, id: ComponentId) -> Option<&ComponentEntry> {
        self.components.iter().find(|e| e.id == id)
    }
}

impl ComponentEntry {
    fn validate(&self) -> Result<(), ManifestError> {
        let field = |name: &str| format!("components.{}.{name}", self.id.slug());
        validate_version(&field("version"), &self.version)?;
        if let Some(min) = &self.min_millivolt_version {
            validate_version(&field("min_millivolt_version"), min)?;
        }
        if self.install_method != self.id.install_method() {
            return Err(invalid(
                field("install_method"),
                format!(
                    "{:?} is not allowed for this component (expected {:?})",
                    self.install_method,
                    self.id.install_method()
                ),
            ));
        }
        if let Some(publisher) = &self.authenticode_publisher
            && (publisher.is_empty()
                || publisher.len() > 128
                || !publisher.chars().all(|c| c == ' ' || c.is_ascii_graphic()))
        {
            return Err(invalid(
                field("authenticode_publisher"),
                "must be 1-128 printable ASCII characters",
            ));
        }
        if self.artifacts.len() != 1 {
            // Every current install method takes exactly one artifact.
            return Err(invalid(
                field("artifacts"),
                "exactly one artifact is required",
            ));
        }
        if self.artifacts.len() > MAX_ARTIFACTS_PER_ENTRY {
            return Err(invalid(field("artifacts"), "too many artifacts"));
        }
        for artifact in &self.artifacts {
            artifact.validate(&field("artifacts"))?;
            let (required_name, required_ext): (Option<&str>, &str) = match self.install_method {
                InstallMethod::TunerExecutable => (Some("simple-nvidia-undervolt.exe"), ".exe"),
                InstallMethod::PawnIoSetup | InstallMethod::AppInstaller => (None, ".exe"),
                InstallMethod::PawnIoModulesArchive => (None, ".zip"),
                InstallMethod::PresentMonMsi => (None, ".msi"),
                InstallMethod::StreamDeckPluginPackage => (None, ".streamDeckPlugin"),
            };
            if let Some(name) = required_name
                && artifact.file != name
            {
                return Err(invalid(
                    field("artifacts.file"),
                    format!("must be '{name}'"),
                ));
            }
            if !artifact.file.ends_with(required_ext) {
                return Err(invalid(
                    field("artifacts.file"),
                    format!("must end with '{required_ext}'"),
                ));
            }
            let is_archive = self.install_method == InstallMethod::PawnIoModulesArchive;
            if is_archive && artifact.extract.is_empty() {
                return Err(invalid(
                    field("artifacts.extract"),
                    "archive artifacts must list the files to extract",
                ));
            }
            if !is_archive && !artifact.extract.is_empty() {
                return Err(invalid(
                    field("artifacts.extract"),
                    "only archive artifacts may list extracted files",
                ));
            }
            if is_archive
                && let Some(bad) = artifact.extract.iter().find(|x| !x.file.ends_with(".bin"))
            {
                return Err(invalid(
                    field("artifacts.extract"),
                    format!("'{}' is not a PawnIO module (.bin)", bad.file),
                ));
            }
        }
        Ok(())
    }

    /// Effective minimum Millivolt version for this entry.
    pub fn effective_min_version<'a>(&'a self, manifest: &'a ComponentsManifest) -> &'a str {
        self.min_millivolt_version
            .as_deref()
            .unwrap_or(&manifest.min_millivolt_version)
    }
}

impl Artifact {
    fn validate(&self, field: &str) -> Result<(), ManifestError> {
        validate_file_name(&format!("{field}.file"), &self.file)?;
        validate_download_url(&self.url)?;
        validate_sha256(&format!("{field}.sha256"), &self.sha256)?;
        if self.size == 0 || self.size > MAX_ARTIFACT_BYTES {
            return Err(invalid(
                format!("{field}.size"),
                format!("must be 1..={MAX_ARTIFACT_BYTES} bytes"),
            ));
        }
        if self.extract.len() > MAX_EXTRACT_PER_ARTIFACT {
            return Err(invalid(format!("{field}.extract"), "too many files"));
        }
        let mut names: Vec<String> = Vec::new();
        for x in &self.extract {
            validate_file_name(&format!("{field}.extract.file"), &x.file)?;
            validate_sha256(&format!("{field}.extract.sha256"), &x.sha256)?;
            if x.size == 0 || x.size > MAX_EXTRACTED_FILE_BYTES {
                return Err(invalid(
                    format!("{field}.extract.size"),
                    format!("must be 1..={MAX_EXTRACTED_FILE_BYTES} bytes"),
                ));
            }
            let lower = x.file.to_ascii_lowercase();
            if names.contains(&lower) {
                return Err(invalid(format!("{field}.extract"), "duplicate file"));
            }
            names.push(lower);
        }
        Ok(())
    }
}

/// `[0-9A-Za-z.+-]{1,32}`, starting with a digit.
pub fn validate_version(field: &str, version: &str) -> Result<(), ManifestError> {
    let ok = !version.is_empty()
        && version.len() <= 32
        && version.as_bytes()[0].is_ascii_digit()
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
        && !version.contains("..");
    if ok {
        Ok(())
    } else {
        Err(invalid(
            field,
            format!("'{version}' is not a valid version"),
        ))
    }
}

/// Plain file name: `[A-Za-z0-9._-]{1,64}`, no leading dot, no `..`, no reserved device names.
pub fn validate_file_name(field: &str, name: &str) -> Result<(), ManifestError> {
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    let ok = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && !reserved
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(invalid(field, format!("'{name}' is not a plain file name")))
    }
}

/// 64 lowercase hex characters.
pub fn validate_sha256(field: &str, hex: &str) -> Result<(), ManifestError> {
    if hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        Err(invalid(field, "must be 64 lowercase hex characters"))
    }
}

/// Validate a download URL (manifest entry or redirect `Location`) against the hardcoded
/// allowlist. Returns the lowercase host on success.
///
/// Rules: printable ASCII only, `https://` scheme, no userinfo (`@`), no explicit port (`:`), no
/// percent-encoding or backslashes in the host, host exactly in [`ALLOWED_DOWNLOAD_HOSTS`]
/// (so `github.com.evil.com`, `evil.com/github.com` and trailing-dot hosts all fail), and a path.
pub fn validate_download_url(url: &str) -> Result<String, ManifestError> {
    let reject = |why: &str| Err(ManifestError::UrlRejected(format!("{why}: '{url}'")));
    if url.len() > MAX_URL_LEN {
        return reject("URL too long");
    }
    if !url.bytes().all(|b| b.is_ascii_graphic()) {
        return reject("URL contains whitespace, control or non-ASCII characters");
    }
    if url.contains('\\') {
        return reject("URL contains a backslash");
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return reject("only https:// URLs are allowed");
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    if authority.is_empty() {
        return reject("URL has no host");
    }
    if authority.contains('@') {
        return reject("URLs with user info are not allowed");
    }
    if authority.contains(':') {
        return reject("URLs with an explicit port are not allowed");
    }
    if authority.contains('%') {
        return reject("percent-encoded hosts are not allowed");
    }
    let host = authority.to_ascii_lowercase();
    if !ALLOWED_DOWNLOAD_HOSTS.contains(&host.as_str()) {
        return reject("host is not on the download allowlist");
    }
    if !tail.starts_with('/') || tail.len() < 2 {
        return reject("URL has no path");
    }
    Ok(host)
}

/// Compare dotted versions numerically (`2.2.0.0 == 2.2.0`, `1.0.10 > 1.0.9`). A pre-release
/// suffix (`-rc1`) sorts before the release; build metadata (`+abc`) is ignored. Non-numeric
/// segments compare as text.
/// A version as users read it: Windows' four-part `2.6.1.0` (registry `DisplayVersion`) shows as
/// `2.6.1`, like the manifest's own versions. Other versions are returned unchanged.
pub fn display_version(v: &str) -> &str {
    match v.strip_suffix(".0") {
        Some(three) if v.split('.').count() == 4 => three,
        _ => v,
    }
}

pub fn compare_versions(a: &str, b: &str) -> Ordering {
    fn split(v: &str) -> (Vec<&str>, Option<&str>) {
        let v = v.split('+').next().unwrap_or(v);
        let (core, pre) = match v.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (v, None),
        };
        (core.split('.').collect(), pre)
    }
    let (ca, pa) = split(a);
    let (cb, pb) = split(b);
    let len = ca.len().max(cb.len());
    for i in 0..len {
        let x = ca.get(i).copied().unwrap_or("0");
        let y = cb.get(i).copied().unwrap_or("0");
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            _ => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    match (pa, pb) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(x), Some(y)) => x.cmp(y),
    }
}

// ---------------------------------------------------------------------------
// Component Manager status contracts (GetComponentStatuses).
// ---------------------------------------------------------------------------

/// Where the accepted manifest came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManifestSource {
    /// Shipped next to `millivolt-hw-service.exe` by the installer.
    Bundled,
    /// Fetched from Millivolt's GitHub Releases.
    Downloaded,
}

/// Summary of the accepted, signature-verified manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSummary {
    pub manifest_version: u64,
    pub published_at: String,
    pub source: ManifestSource,
    /// True while the compiled-in verification key is the dev/test key (not for release).
    pub signing_key_is_dev: bool,
}

/// Install state of one component relative to the vetted manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ComponentState {
    NotInstalled,
    UpToDate,
    UpdateAvailable,
    /// Installed version is newer than the vetted one (installed outside Millivolt). Never downgraded automatically.
    NewerThanVetted,
    /// Not listed in the accepted manifest (or no manifest accepted yet).
    NotInManifest,
    /// The vetted entry needs a newer Millivolt.
    RequiresNewerMillivolt {
        min_version: String,
    },
    /// Installed but failing its health check.
    Unhealthy {
        reason: String,
    },
    /// Installed by the desktop app at user level, not by `hw-service` (Stream Deck plugin, 1.1.0).
    ManagedByDesktop,
}

/// Status row for one component.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentStatus {
    pub id: ComponentId,
    pub installed_version: Option<String>,
    pub vetted_version: Option<String>,
    pub state: ComponentState,
    /// Version a rollback would restore, when one is kept.
    pub rollback_version: Option<String>,
    /// Download size of the vetted artifact, for the UI.
    pub download_bytes: Option<u64>,
}

/// Long-running operation kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentOperation {
    Install,
    Rollback,
    RefreshManifest,
    /// Uninstall an optional component (PawnIO driver or modules, PresentMon).
    Remove,
    /// Install the PawnIO driver (when missing or not working), then the PawnIO modules. The
    /// activity's `component` names the part being installed.
    InstallCpuSensors,
}

/// Progress phase of the running operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallPhase {
    FetchingManifest,
    Downloading,
    Verifying,
    StoppingDependants,
    Installing,
    SmokeTest,
    RollingBack,
    Removing,
    Finalizing,
}

/// The operation currently running in the Component Manager (at most one at a time).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentActivity {
    pub operation: ComponentOperation,
    pub component: Option<ComponentId>,
    pub phase: InstallPhase,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub started_at_unix_s: u64,
}

impl ComponentActivity {
    /// Whether benchmarks, stress tests and Auto-tune wait for this operation. Checking for a
    /// newer component list changes nothing on the card, so it never holds them up. Installs,
    /// removals and rollbacks do; an automatic install after a check claims its own activity.
    pub fn blocks_gpu_tests(&self) -> bool {
        self.operation != ComponentOperation::RefreshManifest
    }
}

/// Whether `activity` holds up benchmarks, stress tests and Auto-tune.
pub fn blocks_gpu_tests(activity: Option<&ComponentActivity>) -> bool {
    activity.is_some_and(ComponentActivity::blocks_gpu_tests)
}

/// Result of the last finished operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentOutcome {
    pub operation: ComponentOperation,
    pub component: Option<ComponentId>,
    pub success: bool,
    pub message: String,
    pub finished_at_unix_s: u64,
}

/// Millivolt installer downloaded and verified by `hw-service` into protected storage, ready for
/// the desktop app to launch through UAC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedAppInstaller {
    pub version: String,
    /// Absolute path inside `%ProgramData%\Millivolt\downloads\millivolt-app\` (outbound only).
    pub path: String,
    pub sha256: String,
    pub authenticode_publisher: Option<String>,
}

/// Full `GetComponentStatuses` payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentsOverview {
    pub service_version: String,
    pub manifest: Option<ManifestSummary>,
    /// Why the last manifest refresh/adoption failed, if it did.
    pub manifest_error: Option<String>,
    pub components: Vec<ComponentStatus>,
    pub activity: Option<ComponentActivity>,
    pub last_outcome: Option<ComponentOutcome>,
    pub pending_reboot: bool,
    pub staged_app_installer: Option<StagedAppInstaller>,
    /// Vetted updates of [`AUTO_UPDATE_COMPONENTS`] install by themselves after a check, and a
    /// vetted Millivolt installer is downloaded ready for one click (user setting, default on).
    #[serde(default = "default_auto_update")]
    pub auto_update: bool,
    /// When the last *successful* check for a newer signed list finished.
    #[serde(default)]
    pub last_checked_unix_s: Option<u64>,
    /// **Install PawnIO CPU sensors** installed the driver, which asked for a restart: the
    /// modules install at the service's first check after Windows restarts.
    #[serde(default)]
    pub cpu_sensors_after_restart: bool,
}

fn default_auto_update() -> bool {
    true
}

/// Components updated without a click when `auto_update` is on: each has a smoke test and an
/// automatic restore on failure. PresentMon, the PawnIO driver and Millivolt itself stay
/// one-click (service restarts, kernel driver / reboot, UAC).
pub const AUTO_UPDATE_COMPONENTS: [ComponentId; 2] = [
    ComponentId::SimpleNvidiaUndervolt,
    ComponentId::PawnIoModules,
];

/// Event-driven checks (service start, logon, resume, opening the Updates page) are skipped when
/// the last successful check is younger than this.
pub const AUTO_CHECK_MIN_INTERVAL_S: u64 = 60 * 60;

impl ComponentsOverview {
    pub fn status(&self, id: ComponentId) -> Option<&ComponentStatus> {
        self.components.iter().find(|c| c.id == id)
    }

    /// Updates waiting for the user: vetted updates not installed yet (service-managed
    /// components), plus a downloaded Millivolt installer. Drives the tray and sidebar badges.
    pub fn updates_waiting(&self) -> usize {
        let pending = self
            .components
            .iter()
            .filter(|c| c.state == ComponentState::UpdateAvailable)
            .filter(|c| c.id != ComponentId::MillivoltApp || self.staged_app_installer.is_none())
            .count();
        pending + usize::from(self.staged_app_installer.is_some())
    }

    /// Whether an automatic (event-driven) check is due at `now_unix_s`: automatic updates are
    /// on, and the list was never checked successfully or the last success is at least
    /// [`AUTO_CHECK_MIN_INTERVAL_S`] old. With automatic updates off, Millivolt contacts GitHub
    /// only when the user chooses **Check for updates**.
    pub fn check_due(&self, now_unix_s: u64) -> bool {
        self.auto_update
            && self
                .last_checked_unix_s
                .is_none_or(|t| now_unix_s.saturating_sub(t) >= AUTO_CHECK_MIN_INTERVAL_S)
    }
}

/// Derive a component's [`ComponentState`] from its installed and vetted versions.
pub fn derive_component_state(
    id: ComponentId,
    installed: Option<&str>,
    vetted: Option<&ComponentEntry>,
    manifest: Option<&ComponentsManifest>,
    running_millivolt_version: &str,
) -> ComponentState {
    if !id.service_managed() {
        return ComponentState::ManagedByDesktop;
    }
    let (Some(entry), Some(manifest)) = (vetted, manifest) else {
        return match installed {
            Some(_) => ComponentState::NotInManifest,
            None => ComponentState::NotInstalled,
        };
    };
    let min = entry.effective_min_version(manifest);
    // Raising min_millivolt_version must never hide the Millivolt app update itself (CMP-9).
    let needs_newer_app = id != ComponentId::MillivoltApp
        && compare_versions(running_millivolt_version, min) == Ordering::Less;
    match installed {
        None if needs_newer_app => ComponentState::RequiresNewerMillivolt {
            min_version: min.to_string(),
        },
        None => ComponentState::NotInstalled,
        Some(v) => match compare_versions(v, &entry.version) {
            Ordering::Equal => ComponentState::UpToDate,
            Ordering::Greater => ComponentState::NewerThanVetted,
            Ordering::Less if needs_newer_app => ComponentState::RequiresNewerMillivolt {
                min_version: min.to_string(),
            },
            Ordering::Less => ComponentState::UpdateAvailable,
        },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn overview_with(states: &[(ComponentId, ComponentState)]) -> ComponentsOverview {
        ComponentsOverview {
            service_version: "0.1.0".into(),
            manifest: None,
            manifest_error: None,
            components: states
                .iter()
                .map(|(id, state)| ComponentStatus {
                    id: *id,
                    installed_version: None,
                    vetted_version: None,
                    state: state.clone(),
                    rollback_version: None,
                    download_bytes: None,
                })
                .collect(),
            activity: None,
            last_outcome: None,
            pending_reboot: false,
            staged_app_installer: None,
            auto_update: true,
            last_checked_unix_s: None,
            cpu_sensors_after_restart: false,
        }
    }

    #[test]
    fn updates_waiting_counts_each_pending_update_once() {
        let mut ov = overview_with(&[
            (ComponentId::PawnIoDriver, ComponentState::UpdateAvailable),
            (ComponentId::PresentMonService, ComponentState::UpToDate),
            (ComponentId::MillivoltApp, ComponentState::UpdateAvailable),
        ]);
        assert_eq!(ov.updates_waiting(), 2);
        // A downloaded installer is the app's pending update, not an extra one.
        ov.staged_app_installer = Some(StagedAppInstaller {
            version: "0.2.0".into(),
            path: "C:\\ProgramData\\Millivolt\\downloads\\millivolt-app\\0.2.0\\setup.exe".into(),
            sha256: SHA_A.into(),
            authenticode_publisher: None,
        });
        assert_eq!(ov.updates_waiting(), 2);
    }

    #[test]
    fn check_is_due_when_never_checked_or_an_hour_has_passed() {
        let mut ov = overview_with(&[]);
        ov.auto_update = true;
        assert!(ov.check_due(1_000));
        ov.last_checked_unix_s = Some(1_000);
        assert!(!ov.check_due(1_000 + AUTO_CHECK_MIN_INTERVAL_S - 1));
        assert!(ov.check_due(1_000 + AUTO_CHECK_MIN_INTERVAL_S));
    }

    #[test]
    fn display_version_drops_only_a_fourth_zero_part() {
        assert_eq!(display_version("2.6.1.0"), "2.6.1");
        assert_eq!(display_version("2.6.1.3"), "2.6.1.3");
        assert_eq!(display_version("1.0"), "1.0");
        assert_eq!(display_version("2.6.0"), "2.6.0");
    }

    #[test]
    fn no_automatic_check_while_automatic_updates_are_off() {
        let mut ov = overview_with(&[]);
        ov.auto_update = false;
        assert!(!ov.check_due(1_000), "never checked, but the switch is off");
        ov.last_checked_unix_s = Some(1_000);
        assert!(!ov.check_due(1_000 + 10 * AUTO_CHECK_MIN_INTERVAL_S));
    }

    #[test]
    fn overview_from_an_older_service_defaults_auto_update_on() {
        let mut v = serde_json::to_value(overview_with(&[])).unwrap();
        let obj = v.as_object_mut().unwrap();
        obj.remove("auto_update");
        obj.remove("last_checked_unix_s");
        let ov: ComponentsOverview = serde_json::from_value(v).unwrap();
        assert!(ov.auto_update);
        assert_eq!(ov.last_checked_unix_s, None);
    }

    const SHA_A: &str = "9af50e576732e2ad21b3bdf52dcaf0245bfded56c0ac49eb199eb747bf62bb40";

    pub(crate) fn sample_manifest_json(version: u64) -> String {
        format!(
            r#"{{
  "schema_version": 1,
  "manifest_version": {version},
  "published_at": "2026-12-10T00:00:00Z",
  "min_millivolt_version": "0.1.0",
  "components": [
    {{
      "id": "simple_nvidia_undervolt",
      "version": "1.0.10",
      "install_method": "tuner_executable",
      "artifacts": [{{
        "file": "simple-nvidia-undervolt.exe",
        "url": "https://github.com/vuplea/simple-nvidia-undervolt/releases/download/v1.0.10/simple-nvidia-undervolt.exe",
        "sha256": "{SHA_A}",
        "size": 8091648
      }}]
    }},
    {{
      "id": "pawn_io_modules",
      "version": "0.2.12",
      "install_method": "pawn_io_modules_archive",
      "artifacts": [{{
        "file": "release_0_2_12.zip",
        "url": "https://github.com/namazso/PawnIO.Modules/releases/download/0.2.12/release_0_2_12.zip",
        "sha256": "09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d",
        "size": 83556,
        "extract": [{{ "file": "AMDFamily17.bin", "sha256": "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91", "size": 10652 }}]
      }}]
    }}
  ]
}}"#
        )
    }

    #[test]
    fn sample_manifest_parses_and_validates() {
        let m = parse_manifest(sample_manifest_json(3).as_bytes()).unwrap();
        assert_eq!(m.manifest_version, 3);
        assert_eq!(
            m.entry(ComponentId::SimpleNvidiaUndervolt).unwrap().version,
            "1.0.10"
        );
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let json = sample_manifest_json(1).replace(
            r#""install_method": "tuner_executable","#,
            r#""install_method": "tuner_executable", "installer_args": "/evil","#,
        );
        assert!(matches!(
            parse_manifest(json.as_bytes()),
            Err(ManifestError::Json(_))
        ));
    }

    #[test]
    fn wrong_install_method_for_component_is_rejected() {
        let json = sample_manifest_json(1).replace(
            r#""install_method": "tuner_executable""#,
            r#""install_method": "present_mon_msi""#,
        );
        assert!(matches!(
            parse_manifest(json.as_bytes()),
            Err(ManifestError::Invalid { .. })
        ));
    }

    #[test]
    fn path_traversal_and_bad_file_names_are_rejected() {
        for bad in [
            "../evil.exe",
            "..\\\\evil.exe",
            "sub/x.bin",
            ".hidden.bin",
            "CON.bin",
            "a..b.bin",
            "",
        ] {
            assert!(
                validate_file_name("f", bad).is_err(),
                "{bad} must be rejected"
            );
        }
        let json = sample_manifest_json(1).replace(
            r#""file": "AMDFamily17.bin""#,
            r#""file": "..\\AMDFamily17.bin""#,
        );
        assert!(parse_manifest(json.as_bytes()).is_err());
    }

    #[test]
    fn disallowed_download_hosts_are_rejected() {
        let ok = [
            "https://github.com/a/b/releases/download/v1/x.exe",
            "https://release-assets.githubusercontent.com/github-production-release-asset/1/2?sp=r&sig=a%2Bb",
            "https://objects.githubusercontent.com/x",
            "https://GitHub.com/a/b",
        ];
        for url in ok {
            assert!(validate_download_url(url).is_ok(), "{url} should pass");
        }
        let bad = [
            "http://github.com/a/b",
            "https://evil.com/x",
            "https://github.com.evil.com/x",
            "https://evil.com/github.com/x",
            "https://github.com@evil.com/x",
            "https://user:pw@github.com/x",
            "https://github.com:8443/x",
            "https://github.com./x",
            "https://gith%75b.com/x",
            "https://xn--github-xyz.com/x",
            "https://github.com",
            "https://github.com/",
            "https:/github.com/x",
            "ftp://github.com/x",
            "https://github.com/a b",
            "https://github.com\\@evil.com/x",
            "file:///C:/Windows/System32/cmd.exe",
        ];
        for url in bad {
            assert!(
                matches!(
                    validate_download_url(url),
                    Err(ManifestError::UrlRejected(_))
                ),
                "{url} must be rejected"
            );
        }
        let json = sample_manifest_json(1).replace(
            "https://github.com/vuplea",
            "https://raw.githubusercontent.com/vuplea",
        );
        assert!(matches!(
            parse_manifest(json.as_bytes()),
            Err(ManifestError::UrlRejected(_))
        ));
    }

    #[test]
    fn rollback_is_refused() {
        assert!(check_manifest_not_rollback(None, 1).is_ok());
        assert!(check_manifest_not_rollback(Some(4), 5).is_ok());
        assert!(matches!(
            check_manifest_not_rollback(Some(5), 5),
            Err(ManifestError::Rollback { .. })
        ));
        assert!(matches!(
            check_manifest_not_rollback(Some(5), 4),
            Err(ManifestError::Rollback { .. })
        ));
    }

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(compare_versions("2.2.0.0", "2.2.0"), Ordering::Equal);
        assert_eq!(compare_versions("1.0.10", "1.0.9"), Ordering::Greater);
        assert_eq!(compare_versions("2.6.1.0", "2.6.1"), Ordering::Equal);
        assert_eq!(compare_versions("1.0.0-rc1", "1.0.0"), Ordering::Less);
        assert_eq!(compare_versions("0.2.12", "0.2.9"), Ordering::Greater);
    }

    #[test]
    fn state_derivation_covers_every_case() {
        let m = parse_manifest(sample_manifest_json(1).as_bytes()).unwrap();
        let tuner = m.entry(ComponentId::SimpleNvidiaUndervolt);
        let id = ComponentId::SimpleNvidiaUndervolt;
        assert_eq!(
            derive_component_state(id, Some("1.0.10"), tuner, Some(&m), "0.1.0"),
            ComponentState::UpToDate
        );
        assert_eq!(
            derive_component_state(id, Some("1.0.9"), tuner, Some(&m), "0.1.0"),
            ComponentState::UpdateAvailable
        );
        assert_eq!(
            derive_component_state(id, Some("1.0.11"), tuner, Some(&m), "0.1.0"),
            ComponentState::NewerThanVetted
        );
        assert_eq!(
            derive_component_state(id, None, tuner, Some(&m), "0.1.0"),
            ComponentState::NotInstalled
        );
        assert!(matches!(
            derive_component_state(id, None, tuner, Some(&m), "0.0.9"),
            ComponentState::RequiresNewerMillivolt { .. }
        ));
        assert_eq!(
            derive_component_state(id, Some("1.0.10"), None, None, "0.1.0"),
            ComponentState::NotInManifest
        );
        assert_eq!(
            derive_component_state(ComponentId::StreamDeckPlugin, None, None, None, "0.1.0"),
            ComponentState::ManagedByDesktop
        );
    }

    #[test]
    fn slugs_round_trip() {
        for id in ComponentId::ALL {
            assert_eq!(ComponentId::from_slug(id.slug()), Some(id));
        }
        assert_eq!(ComponentId::from_slug("../evil"), None);
    }
}

#[cfg(test)]
mod signature_tests {
    //! Signature tests use throwaway keypairs generated in memory; no private key exists on disk.
    use super::tests::sample_manifest_json;
    use super::*;
    use std::io::Cursor;

    struct TestKey {
        kp: minisign::KeyPair,
    }

    impl TestKey {
        /// SLH-DSA, like the release keys.
        fn new() -> Self {
            Self::with(minisign::KeyAlgorithm::SlhDsa)
        }
        fn with(alg: minisign::KeyAlgorithm) -> Self {
            Self {
                kp: minisign::KeyPair::generate_unencrypted_keypair(alg).unwrap(),
            }
        }
        fn public_b64(&self) -> String {
            self.kp.pk.to_base64()
        }
        fn sign(&self, bytes: &[u8], trusted: &str) -> String {
            minisign::sign(
                Some(&self.kp.pk),
                &self.kp.sk,
                Cursor::new(bytes),
                Some(trusted),
                None,
            )
            .unwrap()
            .to_string()
        }
    }

    fn signed(version: u64) -> (TestKey, Vec<u8>, String) {
        let key = TestKey::new();
        let body = sample_manifest_json(version).into_bytes();
        let sig = key.sign(&body, "millivolt components manifest v1");
        (key, body, sig)
    }

    #[test]
    fn valid_signature_is_accepted() {
        let (key, body, sig) = signed(7);
        let m = verify_signed_manifest(&body, &sig, &key.public_b64()).unwrap();
        assert_eq!(m.manifest_version, 7);
    }

    #[test]
    fn tampered_manifest_body_is_rejected() {
        let (key, mut body, sig) = signed(1);
        // Flip one byte inside a SHA-256 (still valid JSON, still a valid hash shape).
        let pos = body.windows(4).position(|w| w == b"9af5").unwrap();
        body[pos] = b'8';
        assert!(matches!(
            verify_signed_manifest(&body, &sig, &key.public_b64()),
            Err(ManifestError::SignatureInvalid(_))
        ));
    }

    #[test]
    fn tampered_trusted_comment_is_rejected() {
        let (key, body, sig) = signed(1);
        let tampered = sig.replace(
            "trusted comment: millivolt components manifest v1",
            "trusted comment: millivolt components manifest v9",
        );
        assert_ne!(tampered, sig);
        assert!(matches!(
            verify_signed_manifest(&body, &tampered, &key.public_b64()),
            Err(ManifestError::SignatureInvalid(_))
        ));
    }

    #[test]
    fn signature_from_another_key_is_rejected() {
        let (_key, body, sig) = signed(1);
        let other = TestKey::new();
        assert!(matches!(
            verify_signed_manifest(&body, &sig, &other.public_b64()),
            Err(ManifestError::SignatureInvalid(_))
        ));
    }

    #[test]
    fn corrupted_signature_bytes_are_rejected() {
        let (key, body, sig) = signed(1);
        let mut lines: Vec<String> = sig.lines().map(str::to_string).collect();
        // Line 2 is the base64 signature: alter one character past the algorithm + key id.
        let mut chars: Vec<char> = lines[1].chars().collect();
        let i = 30;
        chars[i] = if chars[i] == 'A' { 'B' } else { 'A' };
        lines[1] = chars.into_iter().collect();
        let bad = lines.join("\n");
        assert!(verify_signed_manifest(&body, &bad, &key.public_b64()).is_err());
        assert!(matches!(
            verify_signed_manifest(&body, "not a signature", &key.public_b64()),
            Err(ManifestError::BadSignatureFormat(_))
        ));
    }

    #[test]
    fn legacy_non_prehashed_signatures_are_refused() {
        // Ed25519 only: SLH-DSA has no legacy variant.
        let key = TestKey::with(minisign::KeyAlgorithm::Ed25519);
        let body = sample_manifest_json(1).into_bytes();
        let sig = key.sign(&body, "manifest v1");
        // Algorithm bytes "ED" (prehashed) -> "Ed" (legacy). In base64 only the second character
        // changes: 0x45 0x44 encodes as "RU", 0x45 0x64 as "RW" (the third char also carries key-id bits).
        let mut lines: Vec<String> = sig.lines().map(str::to_string).collect();
        assert!(lines[1].starts_with("RU"));
        lines[1] = format!("RW{}", &lines[1][2..]);
        let legacy = lines.join("\n");
        assert!(verify_signed_manifest(&body, &legacy, &key.public_b64()).is_err());
    }

    #[test]
    fn signed_but_invalid_manifest_is_still_rejected() {
        let key = TestKey::new();
        let body = sample_manifest_json(1)
            .replace("https://github.com/vuplea", "https://evil.example/vuplea")
            .into_bytes();
        let sig = key.sign(&body, "t");
        assert!(matches!(
            verify_signed_manifest(&body, &sig, &key.public_b64()),
            Err(ManifestError::UrlRejected(_))
        ));
    }

    #[test]
    fn oversized_manifest_is_rejected_before_parsing() {
        let key = TestKey::new();
        let body = vec![b' '; MAX_MANIFEST_BYTES + 1];
        assert!(matches!(
            verify_signed_manifest(&body, "x", &key.public_b64()),
            Err(ManifestError::TooLarge { .. })
        ));
    }

    #[test]
    fn compiled_in_keys_parse_and_release_builds_carry_a_backup_key() {
        assert!(!crate::MANIFEST_PUBLIC_KEYS.is_empty());
        for key in crate::MANIFEST_PUBLIC_KEYS {
            assert!(
                minisign_verify::PublicKey::from_base64(key).is_ok(),
                "bad key {key}"
            );
        }
        let mut unique = crate::MANIFEST_PUBLIC_KEYS.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            unique.len(),
            crate::MANIFEST_PUBLIC_KEYS.len(),
            "duplicate key"
        );
        if !crate::MANIFEST_KEY_IS_DEV {
            assert_eq!(
                crate::MANIFEST_PUBLIC_KEYS.len(),
                2,
                "release builds need the primary and the backup manifest key"
            );
            // Decided 2026-12-10: release keys are post-quantum SLH-DSA (minisign 2). Their
            // base64 starts with "U0" (algorithm bytes "SL"); Ed25519 keys start with "RW".
            for key in crate::MANIFEST_PUBLIC_KEYS {
                assert!(key.starts_with("U0"), "release key is not SLH-DSA: {key}");
            }
        }
    }

    #[test]
    fn slh_dsa_and_ed25519_keys_only_accept_their_own_signatures() {
        let slh = TestKey::with(minisign::KeyAlgorithm::SlhDsa);
        let ed = TestKey::with(minisign::KeyAlgorithm::Ed25519);
        assert!(slh.public_b64().starts_with("U0"));
        assert!(ed.public_b64().starts_with("RW"));
        let body = sample_manifest_json(1).into_bytes();
        let slh_sig = slh.sign(&body, "manifest v1");
        let ed_sig = ed.sign(&body, "manifest v1");
        assert!(
            slh_sig.len() <= MAX_SIGNATURE_BYTES,
            "{} bytes",
            slh_sig.len()
        );
        assert!(verify_signed_manifest(&body, &slh_sig, &slh.public_b64()).is_ok());
        assert!(verify_signed_manifest(&body, &ed_sig, &ed.public_b64()).is_ok());
        assert!(verify_signed_manifest(&body, &ed_sig, &slh.public_b64()).is_err());
        assert!(verify_signed_manifest(&body, &slh_sig, &ed.public_b64()).is_err());
        // The trusted comment is covered by the SLH-DSA signature too.
        let forged = slh_sig.replace("manifest v1", "manifest v9");
        assert!(verify_signed_manifest(&body, &forged, &slh.public_b64()).is_err());
    }

    #[test]
    fn manifest_signed_by_the_backup_key_verifies_and_unknown_keys_do_not() {
        let primary = TestKey::new();
        let backup = TestKey::new();
        let stranger = TestKey::new();
        let body = sample_manifest_json(1).into_bytes();
        let sig = backup.sign(&body, "manifest v1");
        let trusted = [primary.public_b64(), backup.public_b64()];
        assert!(verify_signed_manifest_with_any(&body, &sig, &trusted).is_ok());
        assert!(matches!(
            verify_signed_manifest_with_any(&body, &sig, &[primary.public_b64()]),
            Err(ManifestError::SignatureInvalid(_))
        ));
        assert!(matches!(
            verify_signed_manifest_with_any(&body, &stranger.sign(&body, "manifest v1"), &trusted),
            Err(ManifestError::SignatureInvalid(_))
        ));
        let mut tampered = body.clone();
        tampered[10] ^= 1;
        assert!(verify_signed_manifest_with_any(&tampered, &sig, &trusted).is_err());
        let none: [&str; 0] = [];
        assert!(matches!(
            verify_signed_manifest_with_any(&body, &sig, &none),
            Err(ManifestError::BadPublicKey(_))
        ));
    }

    /// The manifest shipped in the repo must verify with the compiled-in key. After swapping in
    /// the release key, re-sign `components-manifest.json` or this fails (by design).
    #[test]
    fn repository_manifest_verifies_with_compiled_in_key() {
        let body = include_bytes!("../../../components-manifest.json");
        let sig = include_str!("../../../components-manifest.json.minisig");
        let m = verify_signed_manifest_with_any(body, sig, crate::MANIFEST_PUBLIC_KEYS)
            .expect("repo manifest must verify; re-sign it with tools/manifest-tool");
        for id in [
            ComponentId::SimpleNvidiaUndervolt,
            ComponentId::PresentMonService,
            ComponentId::PawnIoDriver,
            ComponentId::PawnIoModules,
        ] {
            assert!(
                m.entry(id).is_some(),
                "{id:?} missing from the repo manifest"
            );
        }
        let tuner = m.entry(ComponentId::SimpleNvidiaUndervolt).unwrap();
        // The installer bundles this file and `setup storage` accepts only the pinned hash, so
        // both change together (DEVELOPMENT.md section 6).
        assert_eq!(tuner.artifacts[0].sha256, PINNED_TUNER_SHA256_FOR_TEST);
    }

    /// Mirrors `millivolt_tuner::PINNED_TUNER_SHA256` (shared cannot depend on tuner).
    const PINNED_TUNER_SHA256_FOR_TEST: &str =
        "f77b9fe089f128002543a89594efff1924826a12c0cc3caa6f831925117c661f";
}
