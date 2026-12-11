//! Binary SHA-256 verification and `--out-tuning-file` JSON read-back verification.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use millivolt_shared::{ServiceError, StorageHealth, TuningDocument};
use sha2::{Digest, Sha256};

/// Maximum acceptable delta (MHz) between applied curve anchor offset and read-back offset
/// (accounts for NVAPI 7.5 MHz / 15 MHz discrete clock step rounding).
const CURVE_OFFSET_TOLERANCE_MHZ: i32 = 15;

/// Maximum acceptable delta (MHz) between applied memory offset and read-back memory offset.
const MEMORY_OFFSET_TOLERANCE_MHZ: i32 = 10;

/// Compute lowercase hex SHA-256 of a file on disk.
pub fn sha256_file_hex(path: &Path) -> Result<String, std::io::Error> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}

/// SYSTEM runs only vetted binaries from protected storage; checked immediately before every tuner launch:
/// 1. Protected storage root + executable DACL/owner/canonical path must be `Healthy`.
/// 2. Executable SHA-256 must match the pinned vetted hash.
pub fn verify_tuner_before_launch(
    storage_root: &Path,
    tuner_exe: &Path,
    expected_sha256: &str,
) -> Result<(), ServiceError> {
    if let StorageHealth::Insecure { reason } =
        millivolt_win32::acl::verify_storage_paths(storage_root, &[tuner_exe])
    {
        return Err(ServiceError::StorageInsecure { reason });
    }

    verify_sha256_only(tuner_exe, expected_sha256)
}

/// Verify SHA-256 of `tuner_exe` against `expected_sha256` (case-insensitive hex).
pub fn verify_sha256_only(tuner_exe: &Path, expected_sha256: &str) -> Result<(), ServiceError> {
    let actual = sha256_file_hex(tuner_exe).map_err(|e| ServiceError::TunerIntegrityFailed {
        reason: format!("cannot hash '{}': {e}", tuner_exe.display()),
    })?;
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        return Err(ServiceError::TunerIntegrityFailed {
            reason: format!(
                "SHA-256 mismatch for '{}': expected {}, got {}",
                tuner_exe.display(),
                expected_sha256,
                actual
            ),
        });
    }
    Ok(())
}

/// Verify that the live `status --out-tuning-file` read-back matches what `tune --out-tuning-file`
/// just applied.
pub fn verify_readback_matches(
    applied: &TuningDocument,
    readback: &TuningDocument,
) -> Result<(), String> {
    if (applied.memory_offset - readback.memory_offset).abs() > MEMORY_OFFSET_TOLERANCE_MHZ {
        return Err(format!(
            "memory offset mismatch: applied {} MHz, read back {} MHz",
            applied.memory_offset, readback.memory_offset
        ));
    }

    if applied.is_stock() {
        if !readback.is_stock() {
            return Err(format!(
                "expected stock curve after apply, but read back {} non-zero anchor(s) and memory {} MHz",
                readback.curve.len(),
                readback.memory_offset
            ));
        }
        return Ok(());
    }

    if !applied.curve.is_empty() && readback.curve.is_empty() {
        return Err("applied core curve reverted to stock on read-back".into());
    }

    let readback_by_mv: HashMap<u32, i32> =
        readback.curve.iter().map(|p| (p.mv, p.offset)).collect();

    for expected in &applied.curve {
        if expected.offset == 0 {
            continue;
        }
        match readback_by_mv.get(&expected.mv) {
            Some(&actual_offset) => {
                if (expected.offset - actual_offset).abs() > CURVE_OFFSET_TOLERANCE_MHZ {
                    return Err(format!(
                        "anchor {} mV offset mismatch: applied {} MHz, read back {} MHz",
                        expected.mv, expected.offset, actual_offset
                    ));
                }
            }
            None => {
                return Err(format!(
                    "anchor {} mV (offset {} MHz) missing from read-back curve",
                    expected.mv, expected.offset
                ));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::CurvePoint;

    #[test]
    fn sha256_verification_accepts_matching_and_rejects_tampered() {
        let dir = std::env::temp_dir().join(format!("mv_hash_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("dummy.bin");
        std::fs::write(&file, b"millivolt-test-payload").unwrap();

        let hash = sha256_file_hex(&file).unwrap();
        assert!(verify_sha256_only(&file, &hash).is_ok());

        let err = verify_sha256_only(
            &file,
            "0000000000000000000000000000000000000000000000000000000000000000",
        )
        .unwrap_err();
        assert!(matches!(err, ServiceError::TunerIntegrityFailed { .. }));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn readback_matches_within_nvapi_tolerance_and_detects_revert() {
        let applied = TuningDocument {
            doc_type: Some("tuning".into()),
            format_version: Some(1),
            app_version: Some("1.0.10".into()),
            saved_at: None,
            gpu_name: Some("RTX 5070 Ti".into()),
            gpu_pci_ids: None,
            memory_offset: 1000,
            curve: vec![
                CurvePoint {
                    mv: 950,
                    offset: -8,
                    mhz: Some(2632),
                },
                CurvePoint {
                    mv: 1000,
                    offset: -164,
                    mhz: Some(2648),
                },
            ],
        };

        let mut close_readback = applied.clone();
        close_readback.curve[0].offset = -15;
        assert!(verify_readback_matches(&applied, &close_readback).is_ok());

        let mut reverted = applied.clone();
        reverted.curve.clear();
        assert!(verify_readback_matches(&applied, &reverted).is_err());

        let mut bad_mem = applied.clone();
        bad_mem.memory_offset = 0;
        assert!(verify_readback_matches(&applied, &bad_mem).is_err());
    }
}
