//! Side-effect boundaries of the Component Manager, each behind a trait so the whole
//! download -> verify -> install -> smoke test -> rollback pipeline is unit-tested with mocks.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use millivolt_shared::{Clock, GpuSelector, GpuTuner, StorageHealth};
use millivolt_tuner::{SidecarTuner, SidecarTunerConfig, TunerBinary};

use crate::cpu_sensors::PawnIoCpuSensorReader;

/// Response of one HTTPS request (redirects are never followed by the fetcher itself).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchResponse {
    pub status: u16,
    pub location: Option<String>,
}

/// One HTTPS GET without following redirects; the body is streamed to `sink` (max `max_bytes`).
pub trait HttpFetcher: Send + Sync {
    fn get(
        &self,
        host: &str,
        path_and_query: &str,
        max_bytes: u64,
        sink: &mut dyn Write,
        progress: &mut dyn FnMut(u64),
    ) -> Result<FetchResponse, String>;
}

/// Authenticode check with signer-name pinning.
pub trait AuthenticodeVerifier: Send + Sync {
    fn verify_publisher(&self, path: &Path, expected_publisher: &str) -> Result<(), String>;
}

/// Runs a vetted installer and returns its exit code.
pub trait InstallerRunner: Send + Sync {
    fn run(&self, exe: &Path, args: &[String], timeout: Duration) -> Result<i32, String>;
}

/// Installed PresentMon MSI product.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentMonInstall {
    pub version: String,
    /// MSI product code (`{GUID}`), used for `msiexec /x` during a manual rollback.
    pub product_code: String,
}

/// Read-only queries about the machine.
pub trait SystemProbe: Send + Sync {
    fn pawnio_installed_version(&self) -> Option<String>;
    fn presentmon_installed(&self) -> Option<PresentMonInstall>;
    fn service_running(&self, service_name: &str) -> bool;
    /// `HKLM\SOFTWARE\INTEL\PresentMon\Service\sharedMiddlewarePath` points at an existing DLL.
    fn presentmon_middleware_present(&self) -> bool;
    /// When Windows started, in Unix seconds (now minus the uptime), if it can be read.
    fn boot_time_unix_s(&self) -> Option<u64>;
}

/// Things that hold PawnIO handles and must let go during an update.
pub trait DependantControl: Send + Sync {
    fn suspend_pawnio(&self);
    fn resume_pawnio(&self);
    /// Open the PawnIO device (driver smoke test).
    fn pawnio_device_smoke(&self) -> Result<(), String>;
    /// Re-load the module and take one reading (modules smoke test).
    fn pawnio_sensor_smoke(&self) -> Result<(), String>;
}

/// Read-only `status` run of a staged tuner binary.
pub trait TunerSmokeTest: Send + Sync {
    fn smoke(&self, exe: &Path, sha256: &str) -> Result<(), String>;
}

/// Protected-storage filesystem operations (ACLs are no-ops in tests).
pub trait ProtectedFs: Send + Sync {
    fn create_dir_all(&self, root: &Path, dir: &Path) -> Result<(), String>;
    fn protect(&self, path: &Path) -> Result<(), String>;
    fn verify(&self, root: &Path, paths: &[&Path]) -> Result<(), String>;
}

/// All dependencies of the Component Manager.
#[derive(Clone)]
pub struct ComponentDeps {
    pub http: Arc<dyn HttpFetcher>,
    pub authenticode: Arc<dyn AuthenticodeVerifier>,
    pub installer: Arc<dyn InstallerRunner>,
    pub probe: Arc<dyn SystemProbe>,
    pub dependants: Arc<dyn DependantControl>,
    pub tuner_smoke: Arc<dyn TunerSmokeTest>,
    pub fs: Arc<dyn ProtectedFs>,
    pub clock: Arc<dyn Clock>,
}

// ---------------------------------------------------------------------------
// Real implementations
// ---------------------------------------------------------------------------

/// WinHTTP fetcher (30 s per-phase timeout).
pub struct WinHttpFetcher;

impl HttpFetcher for WinHttpFetcher {
    fn get(
        &self,
        host: &str,
        path_and_query: &str,
        max_bytes: u64,
        sink: &mut dyn Write,
        progress: &mut dyn FnMut(u64),
    ) -> Result<FetchResponse, String> {
        millivolt_win32::http::https_get_no_redirect(
            host,
            path_and_query,
            max_bytes,
            30_000,
            sink,
            progress,
        )
        .map(|r| FetchResponse {
            status: r.status,
            location: r.location,
        })
        .map_err(|e| e.to_string())
    }
}

/// `WinVerifyTrust` with whole-chain revocation checking.
pub struct WinAuthenticode;

impl AuthenticodeVerifier for WinAuthenticode {
    fn verify_publisher(&self, path: &Path, expected_publisher: &str) -> Result<(), String> {
        millivolt_win32::authenticode::verify_authenticode_publisher(path, expected_publisher)
    }
}

/// Direct child process in the service's own session (Session 0, SYSTEM).
pub struct ProcessInstallerRunner;

impl InstallerRunner for ProcessInstallerRunner {
    fn run(&self, exe: &Path, args: &[String], timeout: Duration) -> Result<i32, String> {
        let code = millivolt_win32::process::run_direct_with_timeout(exe, args, timeout)
            .map(|out| out.exit_code)
            .map_err(|e| e.to_string())?;
        // Logged for every run, success included: a setup can exit 0 without changing anything.
        tracing::info!(exe = %exe.display(), ?args, code, "vetted installer exited");
        Ok(code)
    }
}

/// Registry/SCM based probe.
pub struct WinSystemProbe;

/// `DisplayName` of the PresentMon MSI product (observed 2026-12-10, PresentMon 2.6.1).
pub const PRESENTMON_DISPLAY_NAME: &str = "Intel(R) PresentMon";
/// Uninstall subkey written by PawnIO setup (observed 2026-12-10, PawnIO 2.2.0).
pub const PAWNIO_UNINSTALL_KEY: &str = "PawnIO";
pub const PAWNIO_SERVICE_NAME: &str = "PawnIO";
pub const PRESENTMON_SERVICE_NAME: &str = "PresentMonSharedService";

impl SystemProbe for WinSystemProbe {
    fn pawnio_installed_version(&self) -> Option<String> {
        millivolt_win32::registry::uninstall_entry_by_key(PAWNIO_UNINSTALL_KEY)
            .and_then(|e| e.display_version)
    }

    fn presentmon_installed(&self) -> Option<PresentMonInstall> {
        let entry =
            millivolt_win32::registry::uninstall_entry_by_display_name(PRESENTMON_DISPLAY_NAME)?;
        Some(PresentMonInstall {
            version: entry.display_version?,
            product_code: entry.key_name,
        })
    }

    fn service_running(&self, service_name: &str) -> bool {
        // State, not PID: kernel-driver services such as PawnIO have no process.
        millivolt_win32::process::service_is_running(service_name)
    }

    fn boot_time_unix_s(&self) -> Option<u64> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        Some(now.saturating_sub(millivolt_win32::process::system_uptime_s()))
    }

    fn presentmon_middleware_present(&self) -> bool {
        millivolt_win32::registry::read_hklm_string(
            r"SOFTWARE\INTEL\PresentMon\Service",
            "sharedMiddlewarePath",
        )
        .is_some_and(|p| Path::new(&p).is_file())
    }
}

/// Bridges the Component Manager to the service's PawnIO CPU sensor reader.
pub struct PawnIoDependants<C: Clock + 'static> {
    pub reader: Arc<PawnIoCpuSensorReader<C>>,
}

impl<C: Clock + 'static> DependantControl for PawnIoDependants<C> {
    fn suspend_pawnio(&self) {
        self.reader.suspend();
    }

    fn resume_pawnio(&self) {
        self.reader.resume();
    }

    fn pawnio_device_smoke(&self) -> Result<(), String> {
        millivolt_win32::pawnio::PawnIoDevice::open()
            .map(drop)
            .map_err(|e| format!("PawnIO device did not open: {e}"))
    }

    fn pawnio_sensor_smoke(&self) -> Result<(), String> {
        let reading = self.reader.force_reinit_and_read();
        if reading.pawnio_active {
            Ok(())
        } else {
            Err(reading
                .status_detail
                .unwrap_or_else(|| "PawnIO module did not load".into()))
        }
    }
}

/// Smoke test through the same verified launch path as real tuning.
pub struct SidecarTunerSmoke {
    pub storage_root: PathBuf,
}

impl TunerSmokeTest for SidecarTunerSmoke {
    fn smoke(&self, exe: &Path, sha256: &str) -> Result<(), String> {
        let mut cfg = SidecarTunerConfig::default_for_storage(&self.storage_root);
        cfg.binary = TunerBinary::Fixed {
            exe: exe.to_path_buf(),
            sha256: sha256.to_string(),
        };
        SidecarTuner::new(cfg)
            .status(GpuSelector::Index(0))
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

/// Real protected-storage ACL operations.
pub struct WinProtectedFs;

impl ProtectedFs for WinProtectedFs {
    fn create_dir_all(&self, root: &Path, dir: &Path) -> Result<(), String> {
        millivolt_win32::acl::create_protected_dir_all(root, dir).map_err(|e| e.to_string())
    }

    fn protect(&self, path: &Path) -> Result<(), String> {
        millivolt_win32::acl::apply_protected_dacl(path).map_err(|e| e.to_string())
    }

    fn verify(&self, root: &Path, paths: &[&Path]) -> Result<(), String> {
        match millivolt_win32::acl::verify_storage_paths(root, paths) {
            StorageHealth::Healthy => Ok(()),
            StorageHealth::Insecure { reason } => Err(reason),
        }
    }
}
