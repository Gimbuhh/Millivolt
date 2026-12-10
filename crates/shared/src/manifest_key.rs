//! The single place that defines which keys verify `components-manifest.json` (AGENTS.md §7.B).
//!
//! These are the **release** keys: post-quantum SLH-DSA-SHA2-128s keys created offline with the
//! minisign 2 CLI by the human operator on 2026-12-10 (AGENTS.md §9 V-14). Only their public
//! halves are here; the private keys never enter the repository or CI. The primary key
//! (`3061EDD1B1013C1F`) signs every manifest; the backup key (`3759A8F846FCAD6B`) is stored
//! offline elsewhere and is used only if the primary is lost (DEVELOPMENT.md §4).

/// Base64 minisign public keys (second line of a minisign `.pub` file) that may sign the
/// manifest. A manifest signed by **any** of them is accepted. Release builds carry two: the
/// primary key used for every release, and a backup key kept offline in a different place, so
/// losing the primary key never strands installed copies (they keep accepting manifests signed
/// with the backup key; the next release then names a new backup).
pub const MANIFEST_PUBLIC_KEYS: &[&str] = &[
    // Primary, key ID 3061EDD1B1013C1F.
    "U0wfPAGx0e1hMKNb65QJNWqewG5R/ZU4l8wBbWaPY4D6eDQ184J64A43",
    // Backup, key ID 3759A8F846FCAD6B.
    "U0xrrfxG+KhZN5mgyjgrnWtZBNO4se1gN9vpU3dy1TomQaxbFKcjriLq",
];

/// True while [`MANIFEST_PUBLIC_KEYS`] is the development key. Surfaced in logs and the
/// Components & Updates tab ("Dev signing key") so a dev-keyed build is never mistaken for a release.
pub const MANIFEST_KEY_IS_DEV: bool = false;

/// Latest signed manifest published on Millivolt's own GitHub Releases.
pub const MANIFEST_RELEASE_URL: &str =
    "https://github.com/Gimbuhh/Millivolt/releases/latest/download/components-manifest.json";

/// Detached minisign signature for [`MANIFEST_RELEASE_URL`].
pub const MANIFEST_SIGNATURE_RELEASE_URL: &str = "https://github.com/Gimbuhh/Millivolt/releases/latest/download/components-manifest.json.minisig";

/// File names of the manifest pair shipped next to `millivolt-hw-service.exe` by the installer.
pub const BUNDLED_MANIFEST_FILE: &str = "components-manifest.json";
pub const BUNDLED_MANIFEST_SIGNATURE_FILE: &str = "components-manifest.json.minisig";
