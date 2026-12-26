//! Named-pipe client bridge to `millivolt-hw-service` + stateful deterministic mock backend
//! for `--mock` mode and unit tests.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use millivolt_shared::{
    ActiveTuningState, ApplyMode, AutoApplySettings, ClientKind, ComponentManager, CurvePoint,
    CurveSpec, GpuSelector, MemorySpec, MockComponentManager, PIPE_NAME, PROTOCOL_VERSION,
    ProfileId, ReferenceCurveDocument, SERVICE_NAME, SafeModeReason, SafetyState, ServiceError,
    ServiceRequest, ServiceResponse, ServiceState, StockCurvePoint, StorageHealth,
    TunerApplyResult, TunerStatus, TuningDocument, TuningProfile, validate_auto_apply,
    validate_profile,
};
use millivolt_win32::pipe::VerifiedPipeStream;

/// High-level typed RPC interface to `millivolt-hw-service`.
pub trait ServiceBackend: Send + Sync {
    fn send(&self, request: ServiceRequest) -> Result<ServiceResponse, ServiceError>;

    /// Number of successful (re)connections so far. A change between two polls means the
    /// service was restarted (or the pipe re-opened), even if no poll ever saw it down.
    fn connection_generation(&self) -> u64 {
        0
    }
}

/// Live Windows named-pipe client verifying the SCM service PID before every connection.
pub struct LiveServiceBridge {
    pipe_name: String,
    stream: Mutex<Option<VerifiedPipeStream>>,
    generation: AtomicU64,
}

impl LiveServiceBridge {
    pub fn new(pipe_name: impl Into<String>) -> Self {
        Self {
            pipe_name: pipe_name.into(),
            stream: Mutex::new(None),
            generation: AtomicU64::new(0),
        }
    }

    pub fn default_pipe() -> Self {
        Self::new(PIPE_NAME)
    }

    fn connect_and_hello(&self) -> Result<VerifiedPipeStream, ServiceError> {
        let mut stream = VerifiedPipeStream::connect_verified(&self.pipe_name, SERVICE_NAME)
            .map_err(|e| ServiceError::Internal {
                message: format!("hw-service unavailable: {e}"),
            })?;
        millivolt_shared::write_frame(
            &mut stream,
            &ServiceRequest::Hello {
                protocol_version: PROTOCOL_VERSION,
                client: ClientKind::DesktopApp,
            },
        )
        .map_err(|e| ServiceError::Internal {
            message: format!("failed sending Hello to hw-service: {e}"),
        })?;

        let ack: ServiceResponse =
            millivolt_shared::read_frame(&mut stream).map_err(|e| ServiceError::Internal {
                message: format!("failed reading HelloAck from hw-service: {e}"),
            })?;
        match ack {
            ServiceResponse::HelloAck { .. } => Ok(stream),
            ServiceResponse::Error { error } => Err(error),
            other => Err(ServiceError::Internal {
                message: format!("unexpected handshake response from hw-service: {other:?}"),
            }),
        }
    }
}

impl ServiceBackend for LiveServiceBridge {
    fn send(&self, request: ServiceRequest) -> Result<ServiceResponse, ServiceError> {
        let mut guard = self.stream.lock().map_err(|_| ServiceError::Internal {
            message: "service pipe mutex poisoned".into(),
        })?;

        let is_mutating = request.is_mutating();
        // Retry once on a stale cached pipe for read-only requests or pre-write failures.
        // Never resend a mutating command after `write_frame` succeeded (a lost reply could
        // otherwise apply a profile or run an installer twice).
        for attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(self.connect_and_hello()?);
                self.generation.fetch_add(1, Ordering::Relaxed);
            }
            let Some(conn) = guard.as_mut() else {
                continue;
            };
            if let Err(err) = millivolt_shared::write_frame(conn, &request) {
                *guard = None;
                if attempt == 1 {
                    return Err(ServiceError::Internal {
                        message: format!("hw-service pipe write error: {err}"),
                    });
                }
                continue;
            }
            match millivolt_shared::read_frame::<_, ServiceResponse>(conn) {
                Ok(resp) => return Ok(resp),
                Err(err) => {
                    *guard = None;
                    if is_mutating {
                        return Err(ServiceError::Internal {
                            message: format!(
                                "hw-service connection lost after sending command (outcome unconfirmed): {err}"
                            ),
                        });
                    }
                    if attempt == 1 {
                        return Err(ServiceError::Internal {
                            message: format!("hw-service pipe read error: {err}"),
                        });
                    }
                }
            }
        }

        Err(ServiceError::Internal {
            message: "hw-service pipe connection failed".into(),
        })
    }

    fn connection_generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Debug)]
struct MockServiceInner {
    state: ServiceState,
    tuner_status: TunerStatus,
    reference_curve: Option<ReferenceCurveDocument>,
    /// Scripted: the next `VerifyActiveTuning` finds the GPU back at stock (a silent driver
    /// reload) — tests and the mock benchmark use it.
    revert_on_next_verify: bool,
}

/// Deterministic stateful mock of `hw-service` for `--mock` mode & automated tests.
pub struct MockServiceBridge {
    inner: Mutex<MockServiceInner>,
    /// Simulated Component Manager; one install phase advances per `GetState` poll.
    components: Arc<MockComponentManager>,
}

impl Default for MockServiceBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl MockServiceBridge {
    pub fn new() -> Self {
        let stock = mock_stock_doc();
        Self {
            inner: Mutex::new(MockServiceInner {
                state: ServiceState {
                    active_tuning: ActiveTuningState::Stock,
                    daily_profile: None,
                    auto_apply: AutoApplySettings::default(),
                    safety: SafetyState::Normal,
                    storage: StorageHealth::Healthy,
                    unclean_stops_24h: 0,
                    driver_resets_24h: 0,
                    pending_reboot: false,
                    component_activity: None,
                    last_driver_reset_unix_s: None,
                    previous_boot_clean: None,
                    reference_curve_stored: false,
                    daily_incidents: None,
                    session_profile: None,
                    daily_paused: false,
                    daily_paused_by_reset: false,
                    file_recovery: Vec::new(),
                    tuning_revision: 1,
                    tdr_monitoring_error: None,
                },
                tuner_status: TunerStatus::from_document(GpuSelector::Index(0), stock),
                reference_curve: None,
                revert_on_next_verify: false,
            }),
            components: Arc::new(MockComponentManager::new()),
        }
    }

    /// The simulated Component Manager (tests script failures / reboots through it).
    pub fn components(&self) -> Arc<MockComponentManager> {
        Arc::clone(&self.components)
    }

    pub fn set_auto_apply_pending(&self, seconds_left: u32) {
        if let Ok(mut g) = self.inner.lock() {
            g.state.safety = SafetyState::AutoApplyPending { seconds_left };
        }
    }

    /// Simulate state files the service had to restore or start over.
    pub fn set_file_recovery(&self, list: Vec<millivolt_shared::FileRecovery>) {
        if let Ok(mut g) = self.inner.lock() {
            g.state.file_recovery = list;
        }
    }

    /// Simulate a display-driver reset seen by the service at `unix_s`.
    pub fn simulate_driver_reset(&self, unix_s: u64) {
        if let Ok(mut g) = self.inner.lock() {
            g.state.last_driver_reset_unix_s = Some(unix_s);
        }
    }

    /// Simulate a silent revert to stock found by the next `VerifyActiveTuning`.
    pub fn revert_on_next_verify(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.revert_on_next_verify = true;
        }
    }

    /// Simulate what the service recorded about the previous Windows shutdown.
    pub fn set_previous_boot_clean(&self, clean: Option<bool>) {
        if let Ok(mut g) = self.inner.lock() {
            g.state.previous_boot_clean = clean;
        }
    }

    /// Current simulated service state (tests).
    pub fn state(&self) -> Option<ServiceState> {
        self.inner.lock().ok().map(|g| g.state.clone())
    }

    pub fn set_safe_mode(&self, reason: SafeModeReason, profile: Option<ProfileId>) {
        if let Ok(mut g) = self.inner.lock() {
            g.state.safety = SafetyState::SafeMode { reason, profile };
            g.state.session_profile = None;
            g.state.active_tuning = ActiveTuningState::Stock;
            g.tuner_status = TunerStatus::from_document(GpuSelector::Index(0), mock_stock_doc());
        }
    }
}

impl ServiceBackend for MockServiceBridge {
    fn send(&self, request: ServiceRequest) -> Result<ServiceResponse, ServiceError> {
        let mut g = self.inner.lock().map_err(|_| ServiceError::Internal {
            message: "mock service mutex poisoned".into(),
        })?;

        match request {
            ServiceRequest::Hello {
                protocol_version, ..
            } => Ok(ServiceResponse::HelloAck {
                protocol_version,
                service_version: "0.1.0-mock".into(),
            }),
            ServiceRequest::GetState => {
                self.components.advance();
                let mut state = g.state.clone();
                state.component_activity = self.components.activity();
                state.pending_reboot = self.components.pending_reboot();
                Ok(ServiceResponse::State {
                    state: Box::new(state),
                })
            }
            ServiceRequest::GetReferenceCurve { gpu: _ } => {
                let stored = g.reference_curve.clone();
                let curve = stored.ok_or_else(|| ServiceError::Validation {
                    message: "No saved reference curve for this graphics card.".into(),
                })?;
                Ok(ServiceResponse::ReferenceCurve {
                    curve: Box::new(curve),
                })
            }
            ServiceRequest::GetTunerStatus { .. } => Ok(ServiceResponse::TunerStatus {
                status: Box::new(g.tuner_status.clone()),
            }),
            ServiceRequest::ApplyProfileIfRevision {
                profile,
                mode,
                expected_revision,
            } => {
                if g.state.tuning_revision != expected_revision {
                    return Err(ServiceError::StaleTuningRevision {
                        expected: expected_revision,
                        current: g.state.tuning_revision,
                    });
                }
                drop(g);
                self.send(ServiceRequest::ApplyProfile {
                    profile: *profile,
                    mode,
                })
            }
            ServiceRequest::ResetToStockIfRevision {
                gpu,
                expected_revision,
            } => {
                if g.state.tuning_revision != expected_revision {
                    return Err(ServiceError::StaleTuningRevision {
                        expected: expected_revision,
                        current: g.state.tuning_revision,
                    });
                }
                drop(g);
                self.send(ServiceRequest::ResetToStock { gpu })
            }
            ServiceRequest::ApplyProfile { profile, mode } => {
                if matches!(g.state.safety, SafetyState::SafeMode { .. }) {
                    return Err(ServiceError::SafeModeActive);
                }
                validate_profile(&profile, g.reference_curve.as_ref()).map_err(|e| {
                    ServiceError::Validation {
                        message: e.to_string(),
                    }
                })?;

                let doc = if matches!(profile.curve, CurveSpec::AdaptiveV1 { .. }) {
                    let reference =
                        g.reference_curve
                            .as_ref()
                            .ok_or_else(|| ServiceError::Validation {
                                message: "Capture a Stock reference first.".into(),
                            })?;
                    millivolt_shared::adaptive::generate(reference, &profile).map_err(|e| {
                        ServiceError::Validation {
                            message: e.to_string(),
                        }
                    })?
                } else {
                    mock_doc_for_profile(&profile)
                };
                let status = TunerStatus::from_document(profile.gpu, doc.clone());
                g.tuner_status = status.clone();
                g.state.safety = SafetyState::Normal;

                g.state.session_profile =
                    (mode == ApplyMode::Session && !profile.is_stock()).then(|| profile.clone());
                if profile.is_stock() {
                    g.state.active_tuning = ActiveTuningState::Stock;
                    g.state.tuning_revision = g.state.tuning_revision.saturating_add(1);
                    if mode == ApplyMode::Daily {
                        g.state.daily_profile = None;
                        g.state.daily_incidents = None;
                        g.state.daily_paused = false;
                    }
                } else {
                    g.state.tuning_revision = g.state.tuning_revision.saturating_add(1);
                    g.state.active_tuning = match mode {
                        ApplyMode::Session => ActiveTuningState::SessionActive {
                            profile_id: profile.id,
                        },
                        ApplyMode::Daily => {
                            // Like hw-service: a new profile (or changed settings) starts a
                            // fresh track record.
                            let same = g.state.daily_profile.as_ref().is_some_and(|d| {
                                d.id == profile.id
                                    && millivolt_shared::tuning_fingerprint(d)
                                        == millivolt_shared::tuning_fingerprint(&profile)
                            });
                            if !same || g.state.daily_incidents.is_none() {
                                g.state.daily_incidents =
                                    Some(millivolt_shared::DailyIncidentTotals {
                                        profile_id: profile.id.clone(),
                                        since_unix_s: std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .map(|d| d.as_secs())
                                            .unwrap_or(0),
                                        unclean_stops: 0,
                                        driver_resets: 0,
                                        last_incident_unix_s: None,
                                    });
                            }
                            g.state.daily_profile = Some(profile.clone());
                            g.state.daily_paused = false;
                            ActiveTuningState::DailyActive {
                                profile_id: profile.id,
                            }
                        }
                    };
                }

                Ok(ServiceResponse::ApplyResult {
                    result: Box::new(TunerApplyResult {
                        applied_tuning: doc,
                        verified_status: status,
                        readback_matched: true,
                        mismatch_detail: None,
                    }),
                    state: Box::new(g.state.clone()),
                })
            }
            ServiceRequest::ResetToStock { gpu } => {
                g.state.session_profile = None;
                g.state.active_tuning = ActiveTuningState::Stock;
                g.state.tuning_revision = g.state.tuning_revision.saturating_add(1);
                g.state.daily_paused = g.state.daily_profile.is_some();
                g.state.daily_paused_by_reset = false;
                if matches!(g.state.safety, SafetyState::AutoApplyPending { .. }) {
                    g.state.safety = SafetyState::Normal;
                }
                g.tuner_status = TunerStatus::from_document(gpu, mock_stock_doc());
                Ok(ServiceResponse::Ok {
                    state: Box::new(g.state.clone()),
                })
            }
            ServiceRequest::CaptureReferenceCurve { .. } => {
                if !matches!(g.state.active_tuning, ActiveTuningState::Stock) {
                    return Err(ServiceError::ReferenceCaptureRequiresStock);
                }
                let curve = ReferenceCurveDocument {
                    doc_type: Some("referenceCurve".into()),
                    format_version: Some(1),
                    app_version: Some("1.0.10-mock".into()),
                    saved_at: Some("2026-12-07T00:00:00Z".into()),
                    gpu_name: Some("NVIDIA GeForce RTX 5070 Ti (Mock)".into()),
                    gpu_pci_ids: Some("10DE:2C05".into()),
                    temp_c: Some(34),
                    // Dense synthetic bins for the offline adaptive editor.
                    curve: (500..=1200)
                        .step_by(5)
                        .map(|mv| StockCurvePoint {
                            mv,
                            mhz: if mv <= 800 {
                                180 + (mv - 500) * 6
                            } else if mv <= 950 {
                                1980 + (mv - 800) * 5
                            } else {
                                2730 + (mv - 950) * 2
                            },
                        })
                        .collect(),
                };
                g.reference_curve = Some(curve.clone());
                g.state.reference_curve_stored = true;
                Ok(ServiceResponse::ReferenceCurve {
                    curve: Box::new(curve),
                })
            }
            ServiceRequest::SkipNextAutoApply => {
                if matches!(g.state.safety, SafetyState::AutoApplyPending { .. }) {
                    g.state.safety = SafetyState::Normal;
                }
                Ok(ServiceResponse::Ok {
                    state: Box::new(g.state.clone()),
                })
            }
            ServiceRequest::SetAutoApply {
                enabled,
                logon_delay_s,
                on_resume,
            } => {
                let next = AutoApplySettings {
                    enabled,
                    logon_delay_s,
                    on_resume,
                };
                validate_auto_apply(&next).map_err(|e| ServiceError::Validation {
                    message: e.to_string(),
                })?;
                g.state.auto_apply = next;
                Ok(ServiceResponse::Ok {
                    state: Box::new(g.state.clone()),
                })
            }
            ServiceRequest::EnterSafeMode => {
                let active_id = match &g.state.active_tuning {
                    ActiveTuningState::DailyActive { profile_id }
                    | ActiveTuningState::SessionActive { profile_id }
                    | ActiveTuningState::ApplyMismatch { profile_id, .. } => {
                        Some(profile_id.clone())
                    }
                    ActiveTuningState::Stock => {
                        g.state.daily_profile.as_ref().map(|p| p.id.clone())
                    }
                };
                g.state.session_profile = None;
                g.state.active_tuning = ActiveTuningState::Stock;
                g.state.safety = SafetyState::SafeMode {
                    reason: SafeModeReason::Manual,
                    profile: active_id,
                };
                g.tuner_status =
                    TunerStatus::from_document(GpuSelector::Index(0), mock_stock_doc());
                Ok(ServiceResponse::Ok {
                    state: Box::new(g.state.clone()),
                })
            }
            ServiceRequest::ClearSafeMode => {
                g.state.safety = SafetyState::Normal;
                g.state.unclean_stops_24h = 0;
                g.state.driver_resets_24h = 0;
                Ok(ServiceResponse::Ok {
                    state: Box::new(g.state.clone()),
                })
            }
            ServiceRequest::DismissFileRecovery {} => {
                g.state.file_recovery.clear();
                Ok(ServiceResponse::Ok {
                    state: Box::new(g.state.clone()),
                })
            }
            ServiceRequest::ReadCpuSensors => Ok(ServiceResponse::CpuSensors {
                reading: millivolt_shared::CpuSensorReading {
                    pawnio_active: true,
                    status_detail: None,
                    temp_c: Some(58.5),
                    package_w: Some(66.2),
                    clock_mhz: Some(5225),
                },
            }),
            ServiceRequest::ReadGameFrames { .. } => Ok(ServiceResponse::GameFrames {
                frames: Default::default(),
            }),
            ServiceRequest::GetComponentStatuses => Ok(ServiceResponse::ComponentStatuses {
                overview: Box::new(self.components.overview()),
            }),
            ServiceRequest::InstallComponent { component } => {
                self.components.start_install(component)?;
                Ok(ServiceResponse::ComponentOperationStarted {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::RollbackComponent { component } => {
                self.components.start_rollback(component)?;
                Ok(ServiceResponse::ComponentOperationStarted {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::RemoveComponent { component } => {
                self.components.start_remove(component)?;
                Ok(ServiceResponse::ComponentOperationStarted {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::InstallCpuSensors {} => {
                self.components.start_install_cpu_sensors()?;
                Ok(ServiceResponse::ComponentOperationStarted {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::RefreshComponentManifest => {
                self.components.start_refresh_manifest()?;
                Ok(ServiceResponse::ComponentOperationStarted {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::SetAutoUpdate { enabled } => {
                self.components.set_auto_update(enabled)?;
                Ok(ServiceResponse::ComponentStatuses {
                    overview: Box::new(self.components.overview()),
                })
            }
            ServiceRequest::VerifyActiveTuning { gpu } => {
                if std::mem::take(&mut g.revert_on_next_verify) {
                    g.tuner_status = TunerStatus::from_document(gpu, mock_stock_doc());
                    if let ActiveTuningState::SessionActive { profile_id }
                    | ActiveTuningState::DailyActive { profile_id } =
                        g.state.active_tuning.clone()
                    {
                        g.state.session_profile = None;
                        g.state.active_tuning = ActiveTuningState::ApplyMismatch {
                            profile_id,
                            detail: "applied core curve reverted to stock on read-back".into(),
                        };
                        return Ok(ServiceResponse::TuningVerified {
                            matched: false,
                            detail: Some(
                                "applied core curve reverted to stock on read-back".into(),
                            ),
                            state: Box::new(g.state.clone()),
                        });
                    }
                }
                let matched = !matches!(
                    g.state.active_tuning,
                    ActiveTuningState::ApplyMismatch { .. }
                );
                Ok(ServiceResponse::TuningVerified {
                    matched,
                    detail: (!matched).then(|| "read-back mismatch".to_string()),
                    state: Box::new(g.state.clone()),
                })
            }
        }
    }
}

fn mock_stock_doc() -> TuningDocument {
    TuningDocument {
        doc_type: Some("tuning".into()),
        format_version: Some(1),
        app_version: Some("1.0.10-mock".into()),
        saved_at: None,
        gpu_name: Some("NVIDIA GeForce RTX 5070 Ti (Mock)".into()),
        gpu_pci_ids: Some("10DE:2C05".into()),
        memory_offset: 0,
        curve: vec![CurvePoint {
            mv: 1040,
            offset: 0,
            mhz: Some(2865),
        }],
    }
}

fn mock_doc_for_profile(profile: &TuningProfile) -> TuningDocument {
    let mut doc = mock_stock_doc();
    let (mv, mhz, mem) = match &profile.curve {
        CurveSpec::Stock => (1040, Some(2865), profile.memory),
        CurveSpec::Preset { preset_id } => {
            let def = preset_id.definition();
            let mem = if matches!(profile.memory, MemorySpec::Stock) {
                def.memory
            } else {
                profile.memory
            };
            (def.max_mv, Some(2745), mem)
        }
        CurveSpec::AdaptiveV1 {
            max_mv, mhz_at_max, ..
        } => (*max_mv, Some(*mhz_at_max), profile.memory),
        CurveSpec::Custom { max_mv, mhz_at_max } => {
            (*max_mv, mhz_at_max.or(Some(2730)), profile.memory)
        }
    };
    doc.memory_offset = match mem {
        MemorySpec::Stock => 0,
        MemorySpec::OffsetMhz(m) => m,
        MemorySpec::OffsetPct(pct) => (14_000.0 * pct / 100.0).round() as i32,
    };
    doc.curve = vec![CurvePoint {
        mv,
        offset: if profile.is_stock() { 0 } else { 150 },
        mhz,
    }];
    doc
}
