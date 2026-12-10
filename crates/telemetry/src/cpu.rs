//! Two-tier CPU & memory sensor provider (AGENTS.md §7.C, H9):
//! - **Tier 1 (PawnIO via `hw-service`)**: queries `ServiceRequest::ReadCpuSensors` over the
//!   verified named pipe for CPU temperature and RAPL package power.
//! - **Tier 2 (PDH fallback, always available)**: Win32 PDH CPU usage %, effective clock MHz,
//!   CPUID brand string, and `GlobalMemoryStatusEx` RAM stats. Temperature & power remain `None`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use millivolt_shared::{
    ClientKind, Clock, CpuSensorProvider, CpuSensorReading, CpuSensorTier, CpuStats, MemStats,
    PROTOCOL_VERSION, SERVICE_NAME, ServiceRequest, ServiceResponse, read_frame, write_frame,
};
use millivolt_win32::pawnio::cpu_identity;
use millivolt_win32::pdh::{PdhCpuSampler, read_system_memory};
use millivolt_win32::pipe::VerifiedPipeStream;
use tracing::{debug, warn};

const SERVICE_RECONNECT_COOLDOWN_MS: u64 = 5_000;

/// Unprivileged Tier 2 CPU & RAM provider using Win32 PDH and `GlobalMemoryStatusEx`.
pub struct PdhCpuSensorProvider {
    cpu_name: String,
    sampler: Mutex<Option<PdhCpuSampler>>,
}

impl Default for PdhCpuSensorProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl PdhCpuSensorProvider {
    pub fn new() -> Self {
        let cpu_name = cpu_identity().brand;
        let sampler = match PdhCpuSampler::open() {
            Ok(s) => Some(s),
            Err(e) => {
                warn!(error = %e, "PDH CPU sampler failed to open; CPU usage/clock will report n/a");
                None
            }
        };
        Self {
            cpu_name,
            sampler: Mutex::new(sampler),
        }
    }
}

impl CpuSensorProvider for PdhCpuSensorProvider {
    fn read_cpu_stats(&self) -> CpuStats {
        let sample = self
            .sampler
            .lock()
            .ok()
            .and_then(|mut guard| guard.as_mut().map(|s| s.sample()))
            .unwrap_or_default();

        CpuStats {
            name: self.cpu_name.clone(),
            // H9: PDH cannot read CPU package temperature or power; never fake zeros.
            temp_c: None,
            usage_pct: sample.usage_pct,
            clock_mhz: sample.clock_mhz,
            package_w: None,
            source: CpuSensorTier::PdhFallback,
        }
    }

    fn read_mem_stats(&self) -> MemStats {
        read_system_memory().unwrap_or_default()
    }
}

/// Abstract client for querying `ServiceRequest::ReadCpuSensors` from `hw-service`.
pub trait ServiceCpuClient: Send + Sync {
    fn read_cpu_sensors(&self) -> Option<CpuSensorReading>;
}

struct PipeConnState {
    stream: Option<VerifiedPipeStream>,
    last_attempt_ms: Option<u64>,
}

/// Live named-pipe client for `ReadCpuSensors` with SCM server-PID verification (§7.A) and
/// automatic backoff reconnection if `hw-service` is stopped or restarts.
pub struct PipeServiceCpuClient<C: Clock> {
    pipe_name: String,
    client_kind: ClientKind,
    clock: Arc<C>,
    conn: Mutex<PipeConnState>,
}

impl<C: Clock> PipeServiceCpuClient<C> {
    pub fn new(pipe_name: impl Into<String>, client_kind: ClientKind, clock: Arc<C>) -> Self {
        Self {
            pipe_name: pipe_name.into(),
            client_kind,
            clock,
            conn: Mutex::new(PipeConnState {
                stream: None,
                last_attempt_ms: None,
            }),
        }
    }

    fn connect(&self) -> Option<VerifiedPipeStream> {
        let mut stream =
            VerifiedPipeStream::connect_verified(&self.pipe_name, SERVICE_NAME).ok()?;
        let hello = ServiceRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client: self.client_kind,
        };
        write_frame(&mut stream, &hello).ok()?;
        let ack: ServiceResponse = read_frame(&mut stream).ok()?;
        match ack {
            ServiceResponse::HelloAck { .. } => Some(stream),
            _ => None,
        }
    }
}

impl<C: Clock> ServiceCpuClient for PipeServiceCpuClient<C> {
    fn read_cpu_sensors(&self) -> Option<CpuSensorReading> {
        let now_ms = self.clock.now_unix_ms();
        let mut guard = self.conn.lock().ok()?;

        if guard.stream.is_none() {
            let can_retry = guard
                .last_attempt_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= SERVICE_RECONNECT_COOLDOWN_MS);
            if !can_retry {
                return None;
            }
            guard.last_attempt_ms = Some(now_ms);
            guard.stream = self.connect();
            if guard.stream.is_none() {
                debug!(pipe = %self.pipe_name, "hw-service pipe unavailable; using PDH CPU fallback");
                return None;
            }
        }

        let stream = guard.stream.as_mut()?;
        if write_frame(stream, &ServiceRequest::ReadCpuSensors).is_err() {
            guard.stream = None;
            return None;
        }
        match read_frame::<_, ServiceResponse>(stream) {
            Ok(ServiceResponse::CpuSensors { reading }) => Some(reading),
            Ok(_) => None,
            Err(_) => {
                guard.stream = None;
                None
            }
        }
    }
}

/// Composite two-tier [`CpuSensorProvider`]: merges Tier 1 (`hw-service` PawnIO) into Tier 2 (PDH).
pub struct TieredCpuSensorProvider<F, S> {
    fallback: F,
    service_client: Option<S>,
    service_enabled: AtomicBool,
}

impl<F: CpuSensorProvider, S: ServiceCpuClient> TieredCpuSensorProvider<F, S> {
    pub fn new(fallback: F, service_client: Option<S>) -> Self {
        let enabled = service_client.is_some();
        Self {
            fallback,
            service_client,
            service_enabled: AtomicBool::new(enabled),
        }
    }

    /// Enable or disable Tier 1 (`hw-service` PawnIO) queries at runtime without restarting.
    pub fn set_service_enabled(&self, enabled: bool) {
        self.service_enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn is_service_enabled(&self) -> bool {
        self.service_client.is_some() && self.service_enabled.load(Ordering::Relaxed)
    }
}

impl<F: CpuSensorProvider, S: ServiceCpuClient> CpuSensorProvider
    for TieredCpuSensorProvider<F, S>
{
    fn read_cpu_stats(&self) -> CpuStats {
        let mut stats = self.fallback.read_cpu_stats();
        if !self.service_enabled.load(Ordering::Relaxed) {
            return stats;
        }
        let Some(ref client) = self.service_client else {
            return stats;
        };

        if let Some(reading) = client.read_cpu_sensors()
            && reading.pawnio_active
        {
            stats.source = CpuSensorTier::PawnIo;
            stats.temp_c = reading.temp_c;
            stats.package_w = reading.package_w;
            if let Some(msr_mhz) = reading.clock_mhz {
                stats.clock_mhz = Some(msr_mhz);
            }
        }
        stats
    }

    fn read_mem_stats(&self) -> MemStats {
        self.fallback.read_mem_stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::MockCpuSensors;

    struct StubServiceClient(Option<CpuSensorReading>);

    impl ServiceCpuClient for StubServiceClient {
        fn read_cpu_sensors(&self) -> Option<CpuSensorReading> {
            self.0.clone()
        }
    }

    #[test]
    fn merges_pawnio_tier1_onto_pdh_tier2() {
        let pdh = MockCpuSensors::new(
            CpuStats {
                name: "AMD Ryzen 7 9800X3D".into(),
                temp_c: None,
                usage_pct: Some(31.5),
                clock_mhz: Some(4700),
                package_w: None,
                source: CpuSensorTier::PdhFallback,
            },
            MemStats {
                ram_used_mb: 12_000,
                ram_total_mb: 32_768,
            },
        );
        let svc = StubServiceClient(Some(CpuSensorReading {
            pawnio_active: true,
            status_detail: None,
            temp_c: Some(61.25),
            package_w: Some(74.8),
            clock_mhz: Some(5225),
        }));

        let provider = TieredCpuSensorProvider::new(pdh, Some(svc));
        let cpu = provider.read_cpu_stats();
        assert_eq!(cpu.source, CpuSensorTier::PawnIo);
        assert_eq!(cpu.temp_c, Some(61.25));
        assert_eq!(cpu.package_w, Some(74.8));
        assert_eq!(cpu.usage_pct, Some(31.5));
        assert_eq!(cpu.clock_mhz, Some(5225));
        assert_eq!(provider.read_mem_stats().ram_total_mb, 32_768);
    }

    #[test]
    fn falls_back_cleanly_to_pdh_when_pawnio_inactive_or_service_offline() {
        let pdh = MockCpuSensors::new(
            CpuStats {
                name: "AMD Ryzen 7 9800X3D".into(),
                temp_c: None,
                usage_pct: Some(15.0),
                clock_mhz: Some(4850),
                package_w: None,
                source: CpuSensorTier::PdhFallback,
            },
            MemStats::default(),
        );
        let svc = StubServiceClient(Some(CpuSensorReading {
            pawnio_active: false,
            status_detail: Some("PawnIO not installed".into()),
            temp_c: None,
            package_w: None,
            clock_mhz: None,
        }));

        let provider = TieredCpuSensorProvider::new(pdh, Some(svc));
        let cpu = provider.read_cpu_stats();
        assert_eq!(cpu.source, CpuSensorTier::PdhFallback);
        assert_eq!(cpu.temp_c, None);
        assert_eq!(cpu.package_w, None);
        assert_eq!(cpu.usage_pct, Some(15.0));
        assert_eq!(cpu.clock_mhz, Some(4850));
    }
}
