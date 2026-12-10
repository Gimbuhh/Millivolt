//! Privileged CPU sensor reader for `millivolt-hw-service` backed by the official signed
//! PawnIO kernel driver (`\\?\GLOBALROOT\Device\PawnIO`) and pinned signed `.bin` modules
//! (AGENTS.md §7.C, H3, H6, H9, H10).
//!
//! Register-decoding helpers are implemented clean-room from public vendor specifications:
//! - AMD Processor Programming Reference (PPR) for Family 17h/19h/1Ah (`THM_TCON_CUR_TMP` SMN
//!   `0x00059800`, `MSR_PWR_UNIT` `0xC001_0299`, `MSR_PKG_ENERGY_STAT` `0xC001_029B`,
//!   `MSR_HARDWARE_PSTATE_STATUS` `0xC001_0293`) and Linux `k10temp` documentation.
//! - Intel 64 and IA-32 Architectures SDM Vol. 4 (`MSR_IA32_TEMPERATURE_TARGET` `0x1A2`,
//!   `MSR_IA32_PACKAGE_THERM_STATUS` `0x1B1`, `MSR_RAPL_POWER_UNIT` `0x606`,
//!   `MSR_PKG_ENERGY_STATUS` `0x611`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use millivolt_shared::{Clock, CpuSensorReading, PrivilegedCpuSensorReader, StorageHealth};
use millivolt_tuner::verify::sha256_file_hex;
use millivolt_win32::acl::verify_storage_paths;
use millivolt_win32::pawnio::{CpuIdentity, CpuVendor, PawnIoDevice, PciBusMutex, cpu_identity};
use tracing::{info, warn};

/// Pinned official `namazso/PawnIO.Modules` release version.
pub const PAWNIO_MODULES_VERSION: &str = "0.2.12";

/// Pinned `AMDFamily17.bin` from `PawnIO.Modules` `v0.2.12` (covers AMD Family 17h–1Ah / Zen 1–5).
pub const AMD_FAMILY17_MODULE_FILE: &str = "AMDFamily17.bin";
pub const AMD_FAMILY17_MODULE_SHA256: &str =
    "dae74615761b78bdf064dfb3e136252ddcc6fc727d88f14738d0e5800d427a91";

/// Pinned `IntelMSR.bin` from `PawnIO.Modules` `v0.2.12` (covers Intel Family 06h MSRs).
pub const INTEL_MSR_MODULE_FILE: &str = "IntelMSR.bin";
pub const INTEL_MSR_MODULE_SHA256: &str =
    "30a5a302283de1e080dfee99e686eca91d7e53e911095cb91a320fb961f1ce12";

// AMD PPR Family 17h–1Ah register addresses.
const AMD_SMN_THM_TCON_CUR_TMP: i64 = 0x0005_9800;
const AMD_MSR_HARDWARE_PSTATE_STATUS: i64 = 0xC001_0293;
const AMD_MSR_PWR_UNIT: i64 = 0xC001_0299;
const AMD_MSR_PKG_ENERGY_STAT: i64 = 0xC001_029B;

// Intel SDM Vol. 4 MSR addresses.
const INTEL_MSR_TEMPERATURE_TARGET: i64 = 0x01A2;
const INTEL_MSR_PACKAGE_THERM_STATUS: i64 = 0x01B1;
const INTEL_MSR_RAPL_POWER_UNIT: i64 = 0x0606;
const INTEL_MSR_PKG_ENERGY_STATUS: i64 = 0x0611;

/// Minimum interval between hardware SMN/MSR polls (cached to prevent client spam).
const MIN_POLL_INTERVAL_MS: u64 = 200;

/// Cooldown before retrying PawnIO open/load if driver or module was unavailable.
const INIT_RETRY_INTERVAL_MS: u64 = 10_000;

/// PCI bus mutex acquisition timeout in milliseconds.
const PCI_MUTEX_TIMEOUT_MS: u32 = 10;

/// Decode AMD Family 17h–1Ah `THM_TCON_CUR_TMP` (SMN `0x00059800`) into °C.
///
/// Per AMD PPR & Linux `k10temp`:
/// - Bits `[31:21]` encode temperature in 0.125 °C increments.
/// - `CUR_TEMP_RANGE_SEL` (bit 19) or `CUR_TEMP_TJ_SEL` (bits `[17:16] == 0b11`) indicates a
///   -49.0 °C range adjustment.
/// - First-generation Zen X-series CPUs report an additional static Tctl offset.
pub fn decode_amd_tctl_temp_c(raw: u32, cpu_brand: &str) -> Option<f32> {
    let steps = (raw >> 21) as f32;
    let mut temp_c = steps * 0.125;

    let range_sel = (raw & (1 << 19)) != 0;
    let tj_sel_offset = (raw & 0x0003_0000) == 0x0003_0000;
    if range_sel || tj_sel_offset {
        temp_c -= 49.0;
    }

    // Legacy Zen 1 / Zen+ Tctl -> Tdie offsets (Zen 2..5 including 9800X3D have 0 offset).
    if cpu_brand.contains("1600X") || cpu_brand.contains("1700X") || cpu_brand.contains("1800X") {
        temp_c -= 20.0;
    } else if cpu_brand.contains("2700X") {
        temp_c -= 10.0;
    } else if cpu_brand.contains("Threadripper 19") || cpu_brand.contains("Threadripper 29") {
        temp_c -= 27.0;
    }

    if temp_c.is_finite() && (-40.0..=150.0).contains(&temp_c) {
        Some(temp_c)
    } else {
        None
    }
}

/// Decode RAPL Energy Status Unit (Joules per increment) from AMD `MSR_PWR_UNIT` (`0xC001_0299`)
/// or Intel `MSR_RAPL_POWER_UNIT` (`0x606`), bits `[12:8]`.
pub fn decode_rapl_energy_unit_j(pwr_unit_raw: u64) -> Option<f64> {
    let esu = ((pwr_unit_raw >> 8) & 0x1F) as i32;
    if esu == 0 || esu > 31 {
        return None;
    }
    let unit = 0.5_f64.powi(esu);
    (unit.is_finite() && unit > 0.0).then_some(unit)
}

/// Compute average package power in Watts from two 32-bit wrapping RAPL energy counter readings.
pub fn compute_rapl_watts(
    prev_raw: u32,
    curr_raw: u32,
    elapsed_ms: u64,
    energy_unit_j: f64,
) -> Option<f32> {
    if elapsed_ms == 0 || !energy_unit_j.is_finite() || energy_unit_j <= 0.0 {
        return None;
    }
    let delta_ticks = curr_raw.wrapping_sub(prev_raw) as f64;
    let watts = (delta_ticks * energy_unit_j) / (elapsed_ms as f64 / 1000.0);
    if watts.is_finite() && (0.0..=1000.0).contains(&watts) {
        Some(watts as f32)
    } else {
        None
    }
}

/// Decode Zen 5 (Family `0x1A`) operating frequency from `MSR_HARDWARE_PSTATE_STATUS` (`0xC001_0293`).
/// Per AMD PPR 57896: `CoreCOF = CurCpuFid[11:0] * 5 MHz`.
pub fn decode_amd_zen5_clock_mhz(hw_pstate_raw: u64) -> Option<u32> {
    let fid = (hw_pstate_raw & 0x0FFF) as u32;
    if fid == 0 {
        return None;
    }
    let mhz = fid.saturating_mul(5);
    (200..=10_000).contains(&mhz).then_some(mhz)
}

/// Decode Intel package temperature from `MSR_IA32_TEMPERATURE_TARGET` (`0x1A2`) and
/// `MSR_IA32_PACKAGE_THERM_STATUS` (`0x1B1`) per Intel SDM Vol. 4.
pub fn decode_intel_pkg_temp_c(temp_target_raw: u64, pkg_therm_status_raw: u64) -> Option<f32> {
    let tj_max = ((temp_target_raw >> 16) & 0xFF) as f32;
    if tj_max <= 0.0 {
        return None;
    }
    let digital_readout = ((pkg_therm_status_raw >> 16) & 0x7F) as f32;
    let temp_c = tj_max - digital_readout;
    if temp_c.is_finite() && (-20.0..=150.0).contains(&temp_c) {
        Some(temp_c)
    } else {
        None
    }
}

enum LoadedBackend {
    AmdZen {
        device: PawnIoDevice,
        pci_mutex: Option<PciBusMutex>,
        energy_unit_j: Option<f64>,
        prev_energy: Option<(u32, u64)>,
    },
    Intel {
        device: PawnIoDevice,
        temp_target_raw: Option<u64>,
        energy_unit_j: Option<f64>,
        prev_energy: Option<(u32, u64)>,
    },
}

struct ReaderState {
    /// Set while the Component Manager updates the PawnIO driver or modules (§7.B): the device
    /// handle is closed and no reopen is attempted until `resume()`.
    suspended: bool,
    backend: Option<LoadedBackend>,
    last_init_attempt_ms: Option<u64>,
    last_status_detail: Option<String>,
    last_reading: Option<(u64, CpuSensorReading)>,
}

/// Real `hw-service` PawnIO CPU sensor reader enforcing protected storage ACLs and SHA-256 (H6).
pub struct PawnIoCpuSensorReader<C: Clock> {
    storage_root: PathBuf,
    cpu: CpuIdentity,
    clock: Arc<C>,
    state: Mutex<ReaderState>,
}

impl<C: Clock> PawnIoCpuSensorReader<C> {
    pub fn new(storage_root: PathBuf, clock: Arc<C>) -> Self {
        let cpu = cpu_identity();
        info!(
            vendor = ?cpu.vendor,
            family = format_args!("0x{:X}", cpu.family),
            model = format_args!("0x{:X}", cpu.model),
            brand = %cpu.brand,
            "initialized PawnIO CPU sensor reader"
        );
        Self {
            storage_root,
            cpu,
            clock,
            state: Mutex::new(ReaderState {
                suspended: false,
                backend: None,
                last_init_attempt_ms: None,
                last_status_detail: None,
                last_reading: None,
            }),
        }
    }

    /// Close the PawnIO handle and stop reopening it (driver/module update in progress).
    pub fn suspend(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.suspended = true;
            state.backend = None;
            state.last_reading = None;
            state.last_status_detail = Some("PawnIO paused for a component update".into());
            info!("PawnIO CPU sensor reader suspended for component update");
        }
    }

    /// Allow the reader to reopen PawnIO on the next read (immediately, without backoff).
    pub fn resume(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.suspended = false;
            state.backend = None;
            state.last_init_attempt_ms = None;
            state.last_reading = None;
            info!("PawnIO CPU sensor reader resumed");
        }
    }

    /// Re-initialize from scratch and take one reading (Component Manager smoke test).
    pub fn force_reinit_and_read(&self) -> CpuSensorReading {
        self.resume();
        self.read_sensors()
    }

    fn expected_module(&self) -> Result<(&'static str, String), String> {
        let (file, pinned) = match self.cpu.vendor {
            CpuVendor::Amd if (0x17..=0x1A).contains(&self.cpu.family) => {
                (AMD_FAMILY17_MODULE_FILE, AMD_FAMILY17_MODULE_SHA256)
            }
            CpuVendor::Intel if self.cpu.family == 0x06 => {
                (INTEL_MSR_MODULE_FILE, INTEL_MSR_MODULE_SHA256)
            }
            _ => {
                return Err(format!(
                    "unsupported CPU for PawnIO sensors ({:?} family 0x{:X} model 0x{:X})",
                    self.cpu.vendor, self.cpu.family, self.cpu.model
                ));
            }
        };
        // Hash of the module set installed from the signed manifest (M5), else the M2 pin.
        let expected = crate::components::records::vetted_module_sha256(&self.storage_root, file)
            .unwrap_or_else(|| pinned.to_string());
        Ok((file, expected))
    }

    fn try_initialize(&self) -> Result<LoadedBackend, String> {
        let (file_name, expected_sha256) = self.expected_module()?;
        let modules_dir = self.storage_root.join("pawnio-modules");
        let module_path = modules_dir.join(file_name);

        // H6 / §4.C: verify protected storage DACL and SHA-256 before loading any module.
        if !module_path.exists() {
            return Err(format!(
                "PawnIO module '{}' not staged in {}",
                file_name,
                modules_dir.display()
            ));
        }

        if let StorageHealth::Insecure { reason } = verify_storage_paths(
            &self.storage_root,
            &[modules_dir.as_path(), module_path.as_path()],
        ) {
            return Err(format!(
                "refusing to load PawnIO module from insecure storage: {reason}"
            ));
        }

        let actual_sha = sha256_file_hex(&module_path)
            .map_err(|e| format!("failed hashing '{}': {e}", module_path.display()))?;
        if !actual_sha.eq_ignore_ascii_case(&expected_sha256) {
            return Err(format!(
                "PawnIO module '{}' SHA-256 mismatch (expected {expected_sha256}, got {actual_sha})",
                module_path.display()
            ));
        }

        let module_bytes = std::fs::read(&module_path)
            .map_err(|e| format!("failed reading '{}': {e}", module_path.display()))?;

        let mut device = PawnIoDevice::open()
            .map_err(|e| format!("PawnIO driver unavailable (not installed or stopped): {e}"))?;
        device
            .load_module(&module_bytes)
            .map_err(|e| format!("PawnIO rejected module '{file_name}': {e}"))?;

        match self.cpu.vendor {
            CpuVendor::Amd => {
                let pci_mutex = match PciBusMutex::open_or_create() {
                    Ok(m) => Some(m),
                    Err(e) => {
                        warn!(error = %e, "could not open Global\\Access_PCI mutex; SMN reads will be skipped");
                        None
                    }
                };
                let energy_unit_j = device
                    .execute("ioctl_read_msr", &[AMD_MSR_PWR_UNIT], 1)
                    .ok()
                    .and_then(|out| out.first().copied())
                    .and_then(|v| decode_rapl_energy_unit_j(v as u64));
                info!(
                    module = file_name,
                    energy_unit_j = ?energy_unit_j,
                    "loaded signed PawnIO AMD module"
                );
                Ok(LoadedBackend::AmdZen {
                    device,
                    pci_mutex,
                    energy_unit_j,
                    prev_energy: None,
                })
            }
            CpuVendor::Intel => {
                let temp_target_raw = device
                    .execute("ioctl_read_msr", &[INTEL_MSR_TEMPERATURE_TARGET], 1)
                    .ok()
                    .and_then(|out| out.first().copied())
                    .map(|v| v as u64);
                let energy_unit_j = device
                    .execute("ioctl_read_msr", &[INTEL_MSR_RAPL_POWER_UNIT], 1)
                    .ok()
                    .and_then(|out| out.first().copied())
                    .and_then(|v| decode_rapl_energy_unit_j(v as u64));
                info!(
                    module = file_name,
                    energy_unit_j = ?energy_unit_j,
                    "loaded signed PawnIO Intel module"
                );
                Ok(LoadedBackend::Intel {
                    device,
                    temp_target_raw,
                    energy_unit_j,
                    prev_energy: None,
                })
            }
            CpuVendor::Other => Err("unsupported CPU vendor".into()),
        }
    }

    fn poll_backend(&self, backend: &mut LoadedBackend, now_ms: u64) -> CpuSensorReading {
        match backend {
            LoadedBackend::AmdZen {
                device,
                pci_mutex,
                energy_unit_j,
                prev_energy,
            } => {
                let temp_c = pci_mutex.as_ref().and_then(|m| {
                    let _guard = m.lock(PCI_MUTEX_TIMEOUT_MS).ok()?;
                    let out = device
                        .execute("ioctl_read_smn", &[AMD_SMN_THM_TCON_CUR_TMP], 1)
                        .ok()?;
                    let raw = (*out.first()?) as u32;
                    decode_amd_tctl_temp_c(raw, &self.cpu.brand)
                });

                let package_w = energy_unit_j.and_then(|unit| {
                    let out = device
                        .execute("ioctl_read_msr", &[AMD_MSR_PKG_ENERGY_STAT], 1)
                        .ok()?;
                    let curr_raw = (*out.first()?) as u32;
                    let watts = prev_energy.and_then(|(prev_raw, prev_ms)| {
                        compute_rapl_watts(prev_raw, curr_raw, now_ms.saturating_sub(prev_ms), unit)
                    });
                    *prev_energy = Some((curr_raw, now_ms));
                    watts
                });

                let clock_mhz = if self.cpu.family == 0x1A {
                    device
                        .execute("ioctl_read_msr", &[AMD_MSR_HARDWARE_PSTATE_STATUS], 1)
                        .ok()
                        .and_then(|out| out.first().copied())
                        .and_then(|v| decode_amd_zen5_clock_mhz(v as u64))
                } else {
                    None
                };

                CpuSensorReading {
                    pawnio_active: true,
                    status_detail: None,
                    temp_c,
                    package_w,
                    clock_mhz,
                }
            }
            LoadedBackend::Intel {
                device,
                temp_target_raw,
                energy_unit_j,
                prev_energy,
            } => {
                let temp_c = temp_target_raw.and_then(|target| {
                    let out = device
                        .execute("ioctl_read_msr", &[INTEL_MSR_PACKAGE_THERM_STATUS], 1)
                        .ok()?;
                    let status = (*out.first()?) as u64;
                    decode_intel_pkg_temp_c(target, status)
                });

                let package_w = energy_unit_j.and_then(|unit| {
                    let out = device
                        .execute("ioctl_read_msr", &[INTEL_MSR_PKG_ENERGY_STATUS], 1)
                        .ok()?;
                    let curr_raw = (*out.first()?) as u32;
                    let watts = prev_energy.and_then(|(prev_raw, prev_ms)| {
                        compute_rapl_watts(prev_raw, curr_raw, now_ms.saturating_sub(prev_ms), unit)
                    });
                    *prev_energy = Some((curr_raw, now_ms));
                    watts
                });

                CpuSensorReading {
                    pawnio_active: true,
                    status_detail: None,
                    temp_c,
                    package_w,
                    clock_mhz: None,
                }
            }
        }
    }
}

impl<C: Clock> PrivilegedCpuSensorReader for PawnIoCpuSensorReader<C> {
    fn read_sensors(&self) -> CpuSensorReading {
        let now_ms = self.clock.now_unix_ms();
        let Ok(mut state) = self.state.lock() else {
            return CpuSensorReading {
                pawnio_active: false,
                status_detail: Some("PawnIO reader mutex poisoned".into()),
                ..Default::default()
            };
        };

        if state.suspended {
            return CpuSensorReading {
                pawnio_active: false,
                status_detail: state.last_status_detail.clone(),
                ..Default::default()
            };
        }

        if let Some((cached_ms, ref cached)) = state.last_reading
            && now_ms.saturating_sub(cached_ms) < MIN_POLL_INTERVAL_MS
        {
            return cached.clone();
        }

        if state.backend.is_none() {
            let should_try = state
                .last_init_attempt_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= INIT_RETRY_INTERVAL_MS);
            if should_try {
                state.last_init_attempt_ms = Some(now_ms);
                match self.try_initialize() {
                    Ok(backend) => {
                        state.backend = Some(backend);
                        state.last_status_detail = None;
                    }
                    Err(reason) => {
                        if state.last_status_detail.as_deref() != Some(reason.as_str()) {
                            warn!(reason = %reason, "PawnIO CPU sensors unavailable; clients will use PDH fallback");
                            state.last_status_detail = Some(reason);
                        }
                    }
                }
            }
        }

        let reading = match state.backend.as_mut() {
            Some(backend) => self.poll_backend(backend, now_ms),
            None => CpuSensorReading {
                pawnio_active: false,
                status_detail: state.last_status_detail.clone(),
                temp_c: None,
                package_w: None,
                clock_mhz: None,
            },
        };

        state.last_reading = Some((now_ms, reading.clone()));
        reading
    }
}

/// Helper to return the expected PawnIO module directory under `storage_root`.
pub fn pawnio_modules_dir(storage_root: &Path) -> PathBuf {
    storage_root.join("pawnio-modules")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_amd_tctl_with_and_without_49c_range_offset() {
        // 50.0 °C = 400 steps of 0.125 °C -> (400 << 21)
        let raw_plain = 400u32 << 21;
        assert_eq!(
            decode_amd_tctl_temp_c(raw_plain, "AMD Ryzen 7 9800X3D"),
            Some(50.0)
        );

        // With RANGE_SEL bit 19 set: 99.0 - 49.0 = 50.0 °C -> (792 << 21) | (1 << 19)
        let raw_range = (792u32 << 21) | (1 << 19);
        assert_eq!(
            decode_amd_tctl_temp_c(raw_range, "AMD Ryzen 7 9800X3D"),
            Some(50.0)
        );

        // With TJ_SEL bits [17:16] == 0b11: 111.5 - 49.0 = 62.5 °C -> (892 << 21) | 0x30000
        let raw_tj = (892u32 << 21) | 0x0003_0000;
        assert_eq!(
            decode_amd_tctl_temp_c(raw_tj, "AMD Ryzen 7 9800X3D"),
            Some(62.5)
        );

        // Legacy Zen 1 1800X offset (-20 °C)
        let raw_zen1 = 560u32 << 21; // 70.0 °C Tctl -> 50.0 °C Tdie
        assert_eq!(
            decode_amd_tctl_temp_c(raw_zen1, "AMD Ryzen 7 1800X"),
            Some(50.0)
        );
    }

    #[test]
    fn decodes_rapl_energy_unit_and_handles_32bit_wraparound() {
        // AMD default ESU = 16 -> 0.5^16 = 15.2587890625 uJ/tick
        let unit = decode_rapl_energy_unit_j(16u64 << 8).unwrap();
        assert!((unit - 1.52587890625e-5).abs() < 1e-12);

        // 65536 ticks in 1000 ms = 1.0 J/s = 1.0 W
        let w = compute_rapl_watts(100, 100 + 65_536, 1_000, unit).unwrap();
        assert!((w - 1.0).abs() < 0.01);

        // Wrapping across u32::MAX: 100 ticks before wrap + 65436 after = 65536 ticks = 1.0 W
        let w_wrap = compute_rapl_watts(u32::MAX - 99, 65_436, 1_000, unit).unwrap();
        assert!((w_wrap - 1.0).abs() < 0.01);

        // Zero elapsed ms must return None (H9).
        assert_eq!(compute_rapl_watts(0, 100, 0, unit), None);
    }

    #[test]
    fn decodes_zen5_clock_and_intel_pkg_temp() {
        // Zen 5: FID = 1045 -> 5225 MHz
        assert_eq!(decode_amd_zen5_clock_mhz(1045), Some(5225));
        assert_eq!(decode_amd_zen5_clock_mhz(0), None);

        // Intel: TjMax = 100 °C, readout = 38 -> 62 °C
        let target = 100u64 << 16;
        let status = 38u64 << 16;
        assert_eq!(decode_intel_pkg_temp_c(target, status), Some(62.0));
    }

    /// Manual live hardware verification for AGENTS.md §9 V-8 (Zen 5 read + tampered module rejection).
    /// Requires PawnIO driver installed and staged modules in `%ProgramData%\Millivolt\pawnio-modules`.
    /// Run elevated or as SYSTEM: `cargo test -p millivolt-hw-service live_pawnio -- --ignored --nocapture`
    #[test]
    #[ignore = "requires installed PawnIO kernel driver and staged signed modules"]
    fn live_pawnio_zen5_and_tampered_module_rejection() {
        let storage_root = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
            .join("Millivolt");

        // 1. Verify PawnIO driver itself rejects a 1-byte tampered copy of AMDFamily17.bin.
        let mod_path = storage_root
            .join("pawnio-modules")
            .join(AMD_FAMILY17_MODULE_FILE);
        let mut tampered = std::fs::read(&mod_path).expect("AMDFamily17.bin must be staged");
        let mid = tampered.len() / 2;
        tampered[mid] ^= 0xFF;
        let mut dev = PawnIoDevice::open().expect("PawnIO device must be openable");
        let tamper_res = dev.load_module(&tampered);
        println!("Tampered module load result: {tamper_res:?}");
        assert!(
            tamper_res.is_err(),
            "PawnIO MUST reject a tampered .bin module!"
        );
        drop(dev);

        // 2. Verify clean signed module reads live CPU temp & RAPL package power across two polls.
        let clock = Arc::new(millivolt_shared::SystemClock);
        let reader = PawnIoCpuSensorReader::new(storage_root, clock);
        let r1 = reader.read_sensors();
        println!("First PawnIO reading: {r1:#?}");
        assert!(r1.pawnio_active, "PawnIO should be active: {r1:?}");
        assert!(r1.temp_c.is_some(), "expected valid Tctl/Tdie temp_c");

        std::thread::sleep(std::time::Duration::from_millis(500));
        let r2 = reader.read_sensors();
        println!("Second PawnIO reading: {r2:#?}");
        assert!(r2.temp_c.is_some());
        assert!(
            r2.package_w.is_some(),
            "expected valid RAPL package_w on second reading"
        );
    }
}
