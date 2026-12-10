//! The single place that defines which key verifies `components-manifest.json` (AGENTS.md §7.B).
//!
//! **RELEASE BLOCKER:** this is the clearly labelled *development* key. Its private half lives
//! only on the developer machine (`%USERPROFILE%\.millivolt-dev\manifest-dev.key`, created by
//! `cargo run -p millivolt-manifest-tool -- keygen`) and is never committed. Before the first
//! public release, replace [`MANIFEST_PUBLIC_KEY`] with the base64 line of the offline release
//! key's minisign `.pub` file and set [`MANIFEST_KEY_IS_DEV`] to `false`.

/// Base64 minisign public key (second line of a minisign `.pub` file).
pub const MANIFEST_PUBLIC_KEY: &str = "RWSSddFZOxGzAtQCfpT9TI2pOQf6CYKYPiKzoq91C3pAWAuq3YGI+bvm";

/// True while [`MANIFEST_PUBLIC_KEY`] is the development key. Surfaced in logs and the
/// Components & Updates tab ("Dev signing key") so a dev-keyed build is never mistaken for a release.
pub const MANIFEST_KEY_IS_DEV: bool = true;

/// Latest signed manifest published on Millivolt's own GitHub Releases.
pub const MANIFEST_RELEASE_URL: &str =
    "https://github.com/Gimbuhh/Millivolt/releases/latest/download/components-manifest.json";

/// Detached minisign signature for [`MANIFEST_RELEASE_URL`].
pub const MANIFEST_SIGNATURE_RELEASE_URL: &str = "https://github.com/Gimbuhh/Millivolt/releases/latest/download/components-manifest.json.minisig";

/// File names of the manifest pair shipped next to `millivolt-hw-service.exe` by the installer.
pub const BUNDLED_MANIFEST_FILE: &str = "components-manifest.json";
pub const BUNDLED_MANIFEST_SIGNATURE_FILE: &str = "components-manifest.json.minisig";
