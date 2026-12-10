//! Extraction of the vetted `PawnIO.Modules` release zip (§9 V-8).
//!
//! The archive itself is SHA-256-pinned by the signed manifest, and only the members it lists
//! are extracted. Members are matched by exact flat name (the upstream zip is flat), size-capped,
//! and individually SHA-256-checked; nothing else in the archive is ever written to disk.

use std::io::Read;
use std::path::Path;

use millivolt_shared::ExtractedFile;
use sha2::{Digest, Sha256};

use super::download::hex;

/// Extract `wanted` from `archive` into `out_dir` (which must exist).
pub fn extract_vetted_members(
    archive: &Path,
    wanted: &[ExtractedFile],
    out_dir: &Path,
) -> Result<(), String> {
    let file =
        std::fs::File::open(archive).map_err(|e| format!("open {}: {e}", archive.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("invalid zip: {e}"))?;
    for item in wanted {
        let mut entry = zip
            .by_name(&item.file)
            .map_err(|e| format!("'{}' missing from archive: {e}", item.file))?;
        if !entry.is_file() || entry.size() != item.size {
            return Err(format!(
                "'{}' has size {} in the archive, expected {}",
                item.file,
                entry.size(),
                item.size
            ));
        }
        let mut data = Vec::with_capacity(item.size as usize);
        // Read one byte past the expected size so an inconsistent header cannot smuggle more data.
        (&mut entry)
            .take(item.size + 1)
            .read_to_end(&mut data)
            .map_err(|e| format!("read '{}': {e}", item.file))?;
        if data.len() as u64 != item.size {
            return Err(format!(
                "'{}' decompressed to an unexpected size",
                item.file
            ));
        }
        let actual = hex(&Sha256::digest(&data));
        if actual != item.sha256 {
            return Err(format!(
                "'{}' SHA-256 mismatch: expected {}, got {actual}",
                item.file, item.sha256
            ));
        }
        let dest = out_dir.join(&item.file);
        std::fs::write(&dest, &data).map_err(|e| format!("write {}: {e}", dest.display()))?;
    }
    Ok(())
}
