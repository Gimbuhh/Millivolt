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

// A local selection record is not an authority for executable hashes. Keep
// signed evidence beside each installed version so rollback survives refresh.
fn vetted_tuner(root: &Path, exe: &Path, hash: &str) -> bool {
    if hash.eq_ignore_ascii_case(crate::PINNED_TUNER_SHA256)
        && exe == crate::tuner_exe_path(root, crate::PINNED_TUNER_VERSION)
    {
        return true;
    }
    let Some(dir) = exe.parent() else {
        return false;
    };
    let current = root.join("state").join("components");
    [dir, current.as_path()].into_iter().any(|base| {
        let (Ok(body), Ok(sig)) = (
            std::fs::read(base.join("manifest.json")),
            std::fs::read_to_string(base.join("manifest.json.minisig")),
        ) else {
            return false;
        };
        let Ok(list) = millivolt_shared::verify_signed_manifest_with_any(
            &body,
            &sig,
            millivolt_shared::MANIFEST_PUBLIC_KEYS,
        ) else {
            return false;
        };
        list.entry(millivolt_shared::ComponentId::SimpleNvidiaUndervolt)
            .is_some_and(|entry| {
                exe == crate::tuner_exe_path(root, &entry.version)
                    && entry
                        .artifacts
                        .first()
                        .is_some_and(|a| a.sha256.eq_ignore_ascii_case(hash))
            })
    })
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

    if !vetted_tuner(storage_root, tuner_exe, expected_sha256) {
        return Err(ServiceError::TunerIntegrityFailed {
            reason: "Tuner version and hash lack signed or built-in approval".into(),
        });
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

    if applied.curve.is_empty() && readback.curve.iter().any(|p| p.offset != 0) {
        return Err(
            "expected stock core curve for memory-only profile, but read back non-zero core offset(s)"
                .into(),
        );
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

/// The document handed to the upstream replay. Upstream refuses any entry for the curve's
/// lowest anchor (it has no control entry) and keeps every anchor a document doesn't name at
/// stock, so the untouched low anchors are left out. The applied curve is the same, and
/// `verify_adaptive` still checks the full plan.
pub fn replay_document(plan: &TuningDocument) -> TuningDocument {
    let first = plan
        .curve
        .iter()
        .position(|p| p.offset != 0)
        .unwrap_or(plan.curve.len());
    TuningDocument {
        curve: plan.curve[first..].to_vec(),
        ..plan.clone()
    }
}

/// Status contains only the contiguous range between nonzero offsets.
/// Missing outer anchors must be Stock. Live MHz varies with temperature.
pub fn verify_adaptive(plan: &TuningDocument, live: &TuningDocument) -> Result<(), String> {
    if plan.gpu_name.is_none()
        || plan.gpu_pci_ids.is_none()
        || plan.gpu_name != live.gpu_name
        || plan.gpu_pci_ids != live.gpu_pci_ids
        || plan.memory_offset != live.memory_offset
    {
        return Err("Adaptive GPU identity or memory offset changed.".into());
    }
    let start = live
        .curve
        .first()
        .and_then(|first| plan.curve.iter().position(|p| p.mv == first.mv))
        .ok_or("Missing or unknown first adaptive anchor.")?;
    if start + live.curve.len() > plan.curve.len() {
        return Err("Unexpected adaptive anchors.".into());
    }
    for (i, p) in plan.curve.iter().enumerate() {
        let actual = i.checked_sub(start).and_then(|j| live.curve.get(j));
        if actual.is_some_and(|a| a.mv != p.mv) || actual.map_or(0, |a| a.offset) != p.offset {
            return Err(format!("Adaptive offset mismatch at {} mV.", p.mv));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::CurvePoint;

    #[test]
    fn adaptive_readback_checks_every_offset_including_untouched_edges() {
        let mut plan: TuningDocument =
            serde_json::from_str(r#"{"gpuName":"test","gpuPciIds":"id"}"#).unwrap();
        plan.curve = [0, 0, 15, 30, 0, -15, 0]
            .into_iter()
            .enumerate()
            .map(|(i, offset)| CurvePoint {
                mv: 700 + i as u32 * 5,
                offset,
                mhz: None,
            })
            .collect();
        let mut sparse = plan.clone();
        sparse.curve = plan.curve[2..6].to_vec();
        assert!(verify_adaptive(&plan, &sparse).is_ok());
        for i in 0..plan.curve.len() {
            let mut altered = plan.clone();
            altered.curve[i].offset += 1;
            assert!(verify_adaptive(&plan, &altered).is_err());
        }
        sparse.curve.remove(2);
        assert!(verify_adaptive(&plan, &sparse).is_err());
        let mut altered = plan.clone();
        altered.memory_offset = 1;
        assert!(verify_adaptive(&plan, &altered).is_err());
        altered = plan.clone();
        altered.gpu_name = None;
        assert!(verify_adaptive(&plan, &altered).is_err());
    }

    #[test]
    fn adaptive_replay_never_names_the_untouched_lowest_anchors() {
        let mut plan: TuningDocument =
            serde_json::from_str(r#"{"gpuName":"test","gpuPciIds":"id","memoryOffset":500}"#)
                .unwrap();
        plan.curve = [0, 0, 15, 0, 30, 30]
            .into_iter()
            .enumerate()
            .map(|(i, offset)| CurvePoint {
                mv: 450 + i as u32 * 5,
                offset,
                mhz: None,
            })
            .collect();
        let replay = replay_document(&plan);
        assert_eq!(replay.curve, plan.curve[2..]);
        assert_eq!(replay.memory_offset, 500);
        assert_eq!(replay.gpu_name, plan.gpu_name);
        assert_eq!(replay.gpu_pci_ids, plan.gpu_pci_ids);
        // What upstream reads back after the replay still verifies against the full plan.
        assert!(verify_adaptive(&plan, &replay).is_ok());
    }

    #[test]
    fn local_hash_cannot_authorize_a_tuner() {
        let root = std::env::temp_dir().join(format!("mv_vet_test_{}", std::process::id()));
        let pinned = crate::tuner_exe_path(&root, crate::PINNED_TUNER_VERSION);
        assert!(vetted_tuner(&root, &pinned, crate::PINNED_TUNER_SHA256));
        assert!(!vetted_tuner(&root, &pinned, &"a".repeat(64)));
        assert!(!vetted_tuner(
            &root,
            &crate::tuner_exe_path(&root, "9.9.9"),
            crate::PINNED_TUNER_SHA256
        ));
    }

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

    #[test]
    fn memory_only_readback_rejects_leftover_core_curve() {
        let applied = TuningDocument {
            doc_type: Some("tuning".into()),
            format_version: Some(1),
            app_version: Some("1.0.11".into()),
            saved_at: None,
            gpu_name: Some("RTX 5070 Ti".into()),
            gpu_pci_ids: None,
            memory_offset: 1000,
            curve: Vec::new(),
        };
        assert!(verify_readback_matches(&applied, &applied).is_ok());

        let mut leftover = applied.clone();
        leftover.curve.push(CurvePoint {
            mv: 900,
            offset: 120,
            mhz: Some(2700),
        });
        assert!(verify_readback_matches(&applied, &leftover).is_err());
    }
}
