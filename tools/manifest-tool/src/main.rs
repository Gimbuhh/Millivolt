#![forbid(unsafe_code)]

//! Developer-only helper for the signed components manifest. Never shipped.
//!
//! - `keygen`: creates a **development** minisign keypair outside the repository, for
//!   experiments. Release keys are made with the official minisign CLI (DEVELOPMENT.md section 4).
//! - `sign`: validates a manifest, then writes `<manifest>.minisig` with the given key
//!   (`tools/publish-manifest.ps1` calls it with the release key).
//!
//! The dev secret key is scrypt-encrypted (standard minisign format, so the official CLI can use
//! it too) with the passphrase from `MILLIVOLT_MANIFEST_KEY_PASSWORD`, or the documented
//! [`DEV_KEY_DEFAULT_PASSPHRASE`]. Its real protection is that it never leaves the developer's
//! profile directory and never verifies a release build.
//! - `verify`: verifies a manifest pair with the compiled-in key (or `--public-key`).
//! - `hash`: prints the SHA-256 and size of an artifact for a manifest entry.
//! - `validate`: checks a manifest against the schema without a signature (CI, before signing).
//! - `set-component` / `bump`: edit a manifest through the typed schema (used by
//!   `tools/update-manifest.ps1` and the release workflow; the result still has to be reviewed
//!   and signed offline with `tools/publish-manifest.ps1`).

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use millivolt_shared::{
    Artifact, ComponentEntry, ComponentId, ComponentsManifest, ExtractedFile, InstallMethod,
};
use sha2::{Digest, Sha256};

/// Default passphrase of the *development* key only (documented in DEVELOPMENT.md).
const DEV_KEY_DEFAULT_PASSPHRASE: &str = "millivolt-dev-key";

fn key_passphrase() -> String {
    std::env::var("MILLIVOLT_MANIFEST_KEY_PASSWORD")
        .unwrap_or_else(|_| DEV_KEY_DEFAULT_PASSPHRASE.to_string())
}

#[derive(Parser)]
#[command(
    name = "millivolt-manifest-tool",
    about = "Dev-only: manifest keygen/sign/verify/hash"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Generate a development keypair into a directory OUTSIDE the repository.
    Keygen {
        /// Output directory (default: %USERPROFILE%\.millivolt-dev).
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
    /// Validate and sign a manifest with the development secret key.
    Sign {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        manifest: PathBuf,
    },
    /// Verify a manifest and its `.minisig` signature.
    Verify {
        #[arg(long)]
        manifest: PathBuf,
        /// Signature file (default: `<manifest>.minisig`).
        #[arg(long)]
        signature: Option<PathBuf>,
        /// Base64 public key (default: any of the compiled-in `MANIFEST_PUBLIC_KEYS`).
        #[arg(long)]
        public_key: Option<String>,
    },
    /// Print SHA-256 and size of a file.
    Hash { file: PathBuf },
    /// Check a manifest against the schema (no signature needed).
    Validate {
        #[arg(long)]
        manifest: PathBuf,
    },
    /// Point one component at a new version, hashing a downloaded copy of its artifact. For a
    /// PawnIO.Modules archive, the files already listed under `extract` are re-hashed from the
    /// new archive (and it fails if one is missing). `millivolt_app` is added when absent.
    SetComponent {
        #[arg(long)]
        manifest: PathBuf,
        /// Manifest id, e.g. `simple_nvidia_undervolt`, `pawn_io_modules`, `millivolt_app`.
        #[arg(long)]
        id: String,
        #[arg(long)]
        version: String,
        /// HTTPS download URL on an allowlisted host.
        #[arg(long)]
        url: String,
        /// Local copy of the file at `url`.
        #[arg(long)]
        file: PathBuf,
    },
    /// Increase `manifest_version` by one and set `published_at`.
    Bump {
        #[arg(long)]
        manifest: PathBuf,
        /// RFC 3339 UTC timestamp, e.g. 2026-12-10T06:17:00Z.
        #[arg(long)]
        published_at: String,
        /// Also end above this version (the one already published), so a list whose number
        /// another merged pull request already used gets a fresh one.
        #[arg(long)]
        above: Option<u64>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Keygen { out_dir } => keygen(out_dir),
        Command::Sign { key, manifest } => sign(&key, &manifest),
        Command::Verify {
            manifest,
            signature,
            public_key,
        } => verify(&manifest, signature, public_key),
        Command::Hash { file } => hash(&file),
        Command::Validate { manifest } => {
            let m = load(&manifest)?;
            println!(
                "OK: manifest v{} ({} components) is valid (signature not checked)",
                m.manifest_version,
                m.components.len()
            );
            Ok(())
        }
        Command::SetComponent {
            manifest,
            id,
            version,
            url,
            file,
        } => set_component(&manifest, &id, &version, &url, &file),
        Command::Bump {
            manifest,
            published_at,
            above,
        } => {
            let mut m = load(&manifest)?;
            m.manifest_version = m.manifest_version.max(above.unwrap_or(0)) + 1;
            m.published_at = published_at;
            save(&manifest, &m)?;
            println!("manifest_version -> {}", m.manifest_version);
            Ok(())
        }
    }
}

fn load(path: &Path) -> Result<ComponentsManifest> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    millivolt_shared::parse_manifest(&bytes)
        .with_context(|| format!("{} failed validation", path.display()))
}

/// Validate, then write 2-space pretty JSON with a trailing newline.
fn save(path: &Path, manifest: &ComponentsManifest) -> Result<()> {
    let mut text = serde_json::to_string_pretty(manifest)?;
    text.push('\n');
    millivolt_shared::parse_manifest(text.as_bytes()).context("edited manifest is invalid")?;
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

fn set_component(
    manifest_path: &Path,
    id: &str,
    version: &str,
    url: &str,
    file: &Path,
) -> Result<()> {
    let mut manifest = load(manifest_path)?;
    let id: ComponentId = serde_json::from_value(serde_json::Value::String(id.to_string()))
        .with_context(|| format!("unknown component id '{id}'"))?;
    let (file_sha256, file_size) = sha256_file(file)?;
    let file_name = url
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .context("URL has no file name")?
        .to_string();

    let index = match manifest.components.iter().position(|c| c.id == id) {
        Some(i) => i,
        None if id == ComponentId::MillivoltApp => {
            manifest.components.push(ComponentEntry {
                id,
                version: version.to_string(),
                min_millivolt_version: None,
                install_method: InstallMethod::AppInstaller,
                authenticode_publisher: None,
                artifacts: Vec::new(),
            });
            manifest.components.len() - 1
        }
        None => bail!("{id:?} is not in the manifest; add it by hand first"),
    };
    let entry = &mut manifest.components[index];
    let extract = match entry.artifacts.first() {
        Some(old) if !old.extract.is_empty() => {
            let bytes =
                std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
            rehash_members(&bytes, &old.extract)?
        }
        _ => Vec::new(),
    };
    entry.version = version.to_string();
    entry.artifacts = vec![Artifact {
        file: file_name,
        url: url.to_string(),
        sha256: file_sha256,
        size: file_size,
        extract,
    }];
    save(manifest_path, &manifest)?;
    println!("{id:?} -> {version}");
    Ok(())
}

/// Hard per-member cap when rehashing extracted archive members (prevents zip-bomb OOM).
const MAX_MEMBER_BYTES: u64 = 16 * 1024 * 1024;

fn sha256_file(path: &Path) -> Result<(String, u64)> {
    let mut f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f
            .read(&mut buf)
            .with_context(|| format!("reading {}", path.display()))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hasher.update(&buf[..n]);
    }
    let hex = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((hex, total))
}

/// Hash the same member names in a new flat archive.
fn rehash_members(archive: &[u8], members: &[ExtractedFile]) -> Result<Vec<ExtractedFile>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(archive)).context("not a zip archive")?;
    members
        .iter()
        .map(|m| {
            let entry = zip
                .by_name(&m.file)
                .with_context(|| format!("{} is missing from the new archive", m.file))?;
            let mut data = Vec::new();
            entry
                .take(MAX_MEMBER_BYTES + 1)
                .read_to_end(&mut data)
                .with_context(|| format!("reading {} from archive", m.file))?;
            if data.len() as u64 > MAX_MEMBER_BYTES {
                bail!(
                    "{} exceeds the {} byte member size limit",
                    m.file,
                    MAX_MEMBER_BYTES
                );
            }
            Ok(ExtractedFile {
                file: m.file.clone(),
                sha256: sha256_hex(&data),
                size: data.len() as u64,
            })
        })
        .collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Repository root (two levels above this crate's manifest directory).
fn repo_root() -> Option<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()?
        .parent()
        .and_then(|p| p.canonicalize().ok())
}

fn keygen(out_dir: Option<PathBuf>) -> Result<()> {
    let out_dir = match out_dir {
        Some(d) => d,
        None => PathBuf::from(std::env::var_os("USERPROFILE").context("USERPROFILE not set")?)
            .join(".millivolt-dev"),
    };
    std::fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let canonical = out_dir.canonicalize()?;
    if let Some(root) = repo_root()
        && canonical.starts_with(&root)
    {
        bail!(
            "refusing to write a private key inside the repository ({}); choose a directory outside {}",
            canonical.display(),
            root.display()
        );
    }
    let key_path = canonical.join("manifest-dev.key");
    let pub_path = canonical.join("manifest-dev.pub");
    if key_path.exists() {
        bail!(
            "{} already exists; delete it first if you really want a new dev key",
            key_path.display()
        );
    }
    // SLH-DSA (post-quantum, minisign 2), like the release keys.
    let kp = minisign::KeyPair::generate_encrypted_keypair(
        minisign::KeyAlgorithm::SlhDsa,
        Some(key_passphrase()),
    )?;
    let sk_box = kp.sk.to_box(Some(
        "Millivolt DEVELOPMENT manifest key - never use for releases",
    ))?;
    let pk_box = kp.pk.to_box()?;
    std::fs::write(&key_path, sk_box.to_string())?;
    std::fs::write(&pub_path, pk_box.to_string())?;
    println!("Development keypair written:");
    println!("  secret: {}", key_path.display());
    println!("  public: {}", pub_path.display());
    println!("Public key (base64) for crates/shared/src/manifest_key.rs:");
    println!("{}", kp.pk.to_base64());
    Ok(())
}

fn sign(key: &Path, manifest_path: &Path) -> Result<()> {
    let bytes = std::fs::read(manifest_path)?;
    let manifest = millivolt_shared::parse_manifest(&bytes)
        .with_context(|| format!("{} failed validation", manifest_path.display()))?;
    let sk_text = std::fs::read_to_string(key)?;
    let sk =
        minisign::SecretKeyBox::from_string(&sk_text)?.into_secret_key(Some(key_passphrase()))?;
    let trusted = format!(
        "millivolt components manifest v{} {}",
        manifest.manifest_version, manifest.published_at
    );
    let sig = minisign::sign(
        None,
        &sk,
        Cursor::new(&bytes),
        Some(&trusted),
        Some("Millivolt components manifest signature"),
    )?;
    let sig_path = signature_path(manifest_path);
    std::fs::write(&sig_path, sig.to_string())?;
    println!(
        "Signed manifest v{} with a {} key -> {}",
        manifest.manifest_version,
        sk.algorithm(),
        sig_path.display()
    );
    Ok(())
}

fn signature_path(manifest: &Path) -> PathBuf {
    let mut name = manifest.as_os_str().to_owned();
    name.push(".minisig");
    PathBuf::from(name)
}

fn verify(manifest: &Path, signature: Option<PathBuf>, public_key: Option<String>) -> Result<()> {
    let bytes = std::fs::read(manifest)?;
    let sig_path = signature.unwrap_or_else(|| signature_path(manifest));
    let sig = std::fs::read_to_string(&sig_path)?;
    let compiled_in = public_key.is_none();
    let keys: Vec<String> = match public_key {
        Some(key) => vec![key],
        None => millivolt_shared::MANIFEST_PUBLIC_KEYS
            .iter()
            .map(|k| k.to_string())
            .collect(),
    };
    let parsed = millivolt_shared::verify_signed_manifest_with_any(&bytes, &sig, &keys)?;
    println!(
        "OK: manifest v{} ({} components) verified{}",
        parsed.manifest_version,
        parsed.components.len(),
        if compiled_in && millivolt_shared::MANIFEST_KEY_IS_DEV {
            " with the DEVELOPMENT key"
        } else {
            ""
        }
    );
    Ok(())
}

fn hash(file: &Path) -> Result<()> {
    let mut f = File::open(file)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hasher.update(&buf[..n]);
    }
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    println!("sha256 {hex}\nsize   {size}");
    Ok(())
}
