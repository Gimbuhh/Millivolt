//! Component Manager tests with deterministic mocks (no network, no installers, no ACL changes).

use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use millivolt_shared::{
    ComponentId, ComponentManager, ComponentState, InstallPhase, ManifestSource, MockClock,
    ServiceError,
};
use sha2::{Digest, Sha256};

use super::deps::*;
use super::*;

static SEQ: AtomicU64 = AtomicU64::new(1);

fn sha(bytes: &[u8]) -> String {
    download::hex(&Sha256::digest(bytes))
}

// ---------------------------------------------------------------------------
// Mocks
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum Route {
    Body(Vec<u8>),
    Redirect(String),
    Status(u16),
}

#[derive(Default)]
struct MockHttp {
    routes: Mutex<HashMap<String, Route>>,
    requests: Mutex<Vec<String>>,
    /// When set, `get` blocks until a message arrives (busy test).
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl MockHttp {
    fn route(&self, url: &str, r: Route) {
        self.routes.lock().unwrap().insert(url.to_string(), r);
    }
    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl HttpFetcher for MockHttp {
    fn get(
        &self,
        host: &str,
        path_and_query: &str,
        max_bytes: u64,
        sink: &mut dyn Write,
        progress: &mut dyn FnMut(u64),
    ) -> Result<FetchResponse, String> {
        if let Some(rx) = self.gate.lock().unwrap().take() {
            let _ = rx.recv_timeout(Duration::from_secs(10));
        }
        let url = format!("https://{host}{path_and_query}");
        self.requests.lock().unwrap().push(url.clone());
        match self.routes.lock().unwrap().get(&url).cloned() {
            Some(Route::Body(b)) => {
                if b.len() as u64 > max_bytes {
                    return Err("body exceeds limit".into());
                }
                sink.write_all(&b).map_err(|e| e.to_string())?;
                progress(b.len() as u64);
                Ok(FetchResponse {
                    status: 200,
                    location: None,
                })
            }
            Some(Route::Redirect(loc)) => Ok(FetchResponse {
                status: 302,
                location: Some(loc),
            }),
            Some(Route::Status(s)) => Ok(FetchResponse {
                status: s,
                location: None,
            }),
            None => Ok(FetchResponse {
                status: 404,
                location: None,
            }),
        }
    }
}

#[derive(Default)]
struct MockAuthenticode {
    /// Simple name each file name is "signed" by.
    signers: Mutex<HashMap<String, String>>,
    calls: AtomicUsize,
}

impl AuthenticodeVerifier for MockAuthenticode {
    fn verify_publisher(&self, path: &Path, expected: &str) -> Result<(), String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        match self.signers.lock().unwrap().get(&name) {
            Some(s) if s == expected => Ok(()),
            Some(s) => Err(format!("signer is '{s}', expected '{expected}'")),
            None => Err("not signed".into()),
        }
    }
}

#[derive(Default)]
struct MockInstaller {
    calls: Mutex<Vec<(PathBuf, Vec<String>)>>,
    exit_codes: Mutex<Vec<i32>>,
    /// Applied to the probe after a successful run (simulates the installer's effect).
    on_run: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl InstallerRunner for MockInstaller {
    fn run(&self, exe: &Path, args: &[String], _t: Duration) -> Result<i32, String> {
        self.calls
            .lock()
            .unwrap()
            .push((exe.to_path_buf(), args.to_vec()));
        if let Some(f) = self.on_run.lock().unwrap().as_ref() {
            f();
        }
        let mut codes = self.exit_codes.lock().unwrap();
        Ok(if codes.is_empty() { 0 } else { codes.remove(0) })
    }
}

#[derive(Default)]
struct MockProbe {
    pawnio: Mutex<Option<String>>,
    presentmon: Mutex<Option<PresentMonInstall>>,
    services_down: Mutex<Vec<String>>,
    /// When Windows started (Unix seconds); change it to simulate a restart.
    boot_unix_s: Mutex<u64>,
}

impl SystemProbe for MockProbe {
    fn pawnio_installed_version(&self) -> Option<String> {
        self.pawnio.lock().unwrap().clone()
    }
    fn presentmon_installed(&self) -> Option<PresentMonInstall> {
        self.presentmon.lock().unwrap().clone()
    }
    fn service_running(&self, name: &str) -> bool {
        !self.services_down.lock().unwrap().iter().any(|s| s == name)
    }
    fn presentmon_middleware_present(&self) -> bool {
        true
    }
    fn boot_time_unix_s(&self) -> Option<u64> {
        Some(*self.boot_unix_s.lock().unwrap())
    }
}

#[derive(Default)]
struct MockDependants {
    suspended: AtomicUsize,
    resumed: AtomicUsize,
    sensor_smoke_fail: Mutex<Option<String>>,
}

impl DependantControl for MockDependants {
    fn suspend_pawnio(&self) {
        self.suspended.fetch_add(1, Ordering::SeqCst);
    }
    fn resume_pawnio(&self) {
        self.resumed.fetch_add(1, Ordering::SeqCst);
    }
    fn pawnio_device_smoke(&self) -> Result<(), String> {
        Ok(())
    }
    fn pawnio_sensor_smoke(&self) -> Result<(), String> {
        match self.sensor_smoke_fail.lock().unwrap().take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

#[derive(Default)]
struct MockTunerSmoke {
    fail: Mutex<Option<String>>,
    calls: Mutex<Vec<PathBuf>>,
}

impl TunerSmokeTest for MockTunerSmoke {
    fn smoke(&self, exe: &Path, sha256: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(exe.to_path_buf());
        if let Some(e) = self.fail.lock().unwrap().take() {
            return Err(e);
        }
        // The smoke test must see the vetted bytes (the pinned fallback is a dummy file here).
        if sha256 == millivolt_tuner::PINNED_TUNER_SHA256 {
            return Ok(());
        }
        let actual = download::sha256_file(exe)?;
        if actual != sha256 {
            return Err("hash mismatch in smoke".into());
        }
        Ok(())
    }
}

#[derive(Default)]
struct MockFs {
    insecure: Mutex<Option<String>>,
}

impl ProtectedFs for MockFs {
    fn create_dir_all(&self, _root: &Path, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())
    }
    fn protect(&self, _path: &Path) -> Result<(), String> {
        Ok(())
    }
    fn verify(&self, _root: &Path, _paths: &[&Path]) -> Result<(), String> {
        match self.insecure.lock().unwrap().clone() {
            Some(r) => Err(r),
            None => Ok(()),
        }
    }
}

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct Key(minisign::KeyPair);

impl Key {
    fn new() -> Self {
        // SLH-DSA, like the release keys.
        Self(
            minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::SlhDsa)
                .unwrap(),
        )
    }
    fn public(&self) -> String {
        self.0.pk.to_base64()
    }
    fn sign(&self, body: &[u8]) -> String {
        minisign::sign(
            Some(&self.0.pk),
            &self.0.sk,
            Cursor::new(body),
            Some("test"),
            None,
        )
        .unwrap()
        .to_string()
    }
}

const MANIFEST_URL: &str =
    "https://github.com/Gimbuhh/Millivolt/releases/latest/download/components-manifest.json";
const SIG_URL: &str = "https://github.com/Gimbuhh/Millivolt/releases/latest/download/components-manifest.json.minisig";

struct H {
    root: PathBuf,
    key: Key,
    http: Arc<MockHttp>,
    auth: Arc<MockAuthenticode>,
    installer: Arc<MockInstaller>,
    probe: Arc<MockProbe>,
    dependants: Arc<MockDependants>,
    smoke: Arc<MockTunerSmoke>,
    fs: Arc<MockFs>,
    synchronous: bool,
    running_version: String,
    /// Written to `settings.json` before each manager is built (`None` keeps what is saved).
    /// Off by default so tests drive installs explicitly.
    auto_update: Option<bool>,
}

/// Artifacts the tests serve.
struct Payloads {
    tuner: Vec<u8>,
    modules_zip: Vec<u8>,
    module_bin: Vec<u8>,
    pawnio_setup: Vec<u8>,
    presentmon_msi: Vec<u8>,
    app_setup: Vec<u8>,
}

fn payloads() -> Payloads {
    let module_bin = b"PAWNIO-MODULE-AMDFamily17-v0.2.13".to_vec();
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut zip_buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        w.start_file("AMDFamily17.bin", opts).unwrap();
        w.write_all(&module_bin).unwrap();
        w.start_file("Evil.bin", opts).unwrap();
        w.write_all(b"not listed, never extracted").unwrap();
        w.finish().unwrap();
    }
    Payloads {
        tuner: b"MZ-simple-nvidia-undervolt-9.0.11".to_vec(),
        modules_zip: zip_buf.into_inner(),
        module_bin,
        pawnio_setup: b"MZ-PawnIO_setup-2.3.0".to_vec(),
        presentmon_msi: b"MSI-PresentMon-2.7.0".to_vec(),
        app_setup: b"MZ-Millivolt-Setup-0.2.0".to_vec(),
    }
}

fn manifest_json(version: u64, p: &Payloads) -> String {
    let gh = "https://github.com";
    format!(
        r#"{{
  "schema_version": 1, "manifest_version": {version}, "published_at": "2026-12-10T00:00:00Z",
  "min_millivolt_version": "0.1.0",
  "components": [
    {{ "id": "simple_nvidia_undervolt", "version": "9.0.11", "install_method": "tuner_executable",
       "artifacts": [{{ "file": "simple-nvidia-undervolt.exe", "url": "{gh}/vuplea/snu/releases/download/v9.0.11/simple-nvidia-undervolt.exe", "sha256": "{}", "size": {} }}] }},
    {{ "id": "pawn_io_modules", "version": "0.2.13", "install_method": "pawn_io_modules_archive",
       "artifacts": [{{ "file": "release_0_2_13.zip", "url": "{gh}/namazso/PawnIO.Modules/releases/download/0.2.13/release_0_2_13.zip", "sha256": "{}", "size": {},
         "extract": [{{ "file": "AMDFamily17.bin", "sha256": "{}", "size": {} }}] }}] }},
    {{ "id": "pawn_io_driver", "version": "2.3.0", "install_method": "pawn_io_setup", "authenticode_publisher": "namazso.eu",
       "artifacts": [{{ "file": "PawnIO_setup.exe", "url": "{gh}/namazso/PawnIO.Setup/releases/download/2.3.0/PawnIO_setup.exe", "sha256": "{}", "size": {} }}] }},
    {{ "id": "present_mon_service", "version": "2.7.0", "install_method": "present_mon_msi", "authenticode_publisher": "Intel Corporation",
       "artifacts": [{{ "file": "PresentMon-v2.7.0.msi", "url": "{gh}/GameTechDev/PresentMon/releases/download/v2.7.0/PresentMon-v2.7.0.msi", "sha256": "{}", "size": {} }}] }},
    {{ "id": "millivolt_app", "version": "0.2.0", "install_method": "app_installer",
       "artifacts": [{{ "file": "Millivolt-Setup-0.2.0.exe", "url": "{gh}/Gimbuhh/Millivolt/releases/download/v0.2.0/Millivolt-Setup-0.2.0.exe", "sha256": "{}", "size": {} }}] }}
  ]
}}"#,
        sha(&p.tuner),
        p.tuner.len(),
        sha(&p.modules_zip),
        p.modules_zip.len(),
        sha(&p.module_bin),
        p.module_bin.len(),
        sha(&p.pawnio_setup),
        p.pawnio_setup.len(),
        sha(&p.presentmon_msi),
        p.presentmon_msi.len(),
        sha(&p.app_setup),
        p.app_setup.len(),
    )
}

impl H {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "mv_components_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let auth = Arc::new(MockAuthenticode::default());
        auth.signers
            .lock()
            .unwrap()
            .insert("PawnIO_setup.exe".into(), "namazso.eu".into());
        auth.signers
            .lock()
            .unwrap()
            .insert("PresentMon-v2.7.0.msi".into(), "Intel Corporation".into());
        Self {
            root,
            key: Key::new(),
            http: Arc::new(MockHttp::default()),
            auth,
            installer: Arc::new(MockInstaller::default()),
            probe: Arc::new(MockProbe::default()),
            dependants: Arc::new(MockDependants::default()),
            smoke: Arc::new(MockTunerSmoke::default()),
            fs: Arc::new(MockFs::default()),
            synchronous: true,
            running_version: "0.1.0".into(),
            auto_update: Some(false),
        }
    }

    fn manager(&self) -> RealComponentManager {
        self.manager_with_bundled(None)
    }

    fn manager_with_bundled(&self, bundled: Option<PathBuf>) -> RealComponentManager {
        if let Some(auto_update) = self.auto_update {
            records::save_settings(
                &self.root,
                &records::ComponentSettings {
                    auto_update,
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let cfg = ComponentManagerConfig {
            storage_root: self.root.clone(),
            bundled_manifest_dir: bundled,
            public_keys: vec![self.key.public()],
            key_is_dev: true,
            running_version: self.running_version.clone(),
            manifest_url: MANIFEST_URL.into(),
            signature_url: SIG_URL.into(),
            synchronous: self.synchronous,
        };
        let deps = ComponentDeps {
            http: self.http.clone(),
            authenticode: self.auth.clone(),
            installer: self.installer.clone(),
            probe: self.probe.clone(),
            dependants: self.dependants.clone(),
            tuner_smoke: self.smoke.clone(),
            fs: self.fs.clone(),
            clock: Arc::new(MockClock::new(1_765_324_800)),
        };
        RealComponentManager::new(cfg, deps)
    }

    /// Publish a signed manifest at the release URLs and serve every artifact.
    fn publish(&self, version: u64, p: &Payloads) -> Vec<u8> {
        let body = manifest_json(version, p).into_bytes();
        self.publish_raw(&body, &self.key.sign(&body));
        self.serve_artifacts(p);
        body
    }

    fn publish_raw(&self, body: &[u8], sig: &str) {
        self.http.route(MANIFEST_URL, Route::Body(body.to_vec()));
        self.http
            .route(SIG_URL, Route::Body(sig.as_bytes().to_vec()));
    }

    fn serve_artifacts(&self, p: &Payloads) {
        // GitHub-style redirect hop to the allowlisted asset host.
        let asset = |name: &str| {
            format!("https://release-assets.githubusercontent.com/asset/{name}?sig=a%2Bb")
        };
        let routes: [(&str, &str, &Vec<u8>); 5] = [
            (
                "https://github.com/vuplea/snu/releases/download/v9.0.11/simple-nvidia-undervolt.exe",
                "tuner",
                &p.tuner,
            ),
            (
                "https://github.com/namazso/PawnIO.Modules/releases/download/0.2.13/release_0_2_13.zip",
                "modules",
                &p.modules_zip,
            ),
            (
                "https://github.com/namazso/PawnIO.Setup/releases/download/2.3.0/PawnIO_setup.exe",
                "pawnio",
                &p.pawnio_setup,
            ),
            (
                "https://github.com/GameTechDev/PresentMon/releases/download/v2.7.0/PresentMon-v2.7.0.msi",
                "pm",
                &p.presentmon_msi,
            ),
            (
                "https://github.com/Gimbuhh/Millivolt/releases/download/v0.2.0/Millivolt-Setup-0.2.0.exe",
                "app",
                &p.app_setup,
            ),
        ];
        for (url, name, bytes) in routes {
            self.http.route(url, Route::Redirect(asset(name)));
            self.http.route(&asset(name), Route::Body(bytes.clone()));
        }
    }

    fn refreshed(&self, version: u64, p: &Payloads) -> RealComponentManager {
        self.publish(version, p);
        let m = self.manager();
        m.start_refresh_manifest().unwrap();
        assert_outcome(&m, true);
        m
    }

    /// Pretend the installer staged the pinned tuner (fallback) earlier.
    fn stage_pinned_tuner(&self) {
        let exe =
            millivolt_tuner::tuner_exe_path(&self.root, millivolt_tuner::PINNED_TUNER_VERSION);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let bytes = b"pinned-tuner";
        std::fs::write(&exe, bytes).unwrap();
        std::fs::create_dir_all(records::components_state_dir(&self.root)).unwrap();
        records::save_tuner_record(
            &self.root,
            &millivolt_tuner::ActiveTunerRecord {
                schema_version: millivolt_tuner::ACTIVE_RECORD_SCHEMA_VERSION,
                active: millivolt_tuner::TunerVersionRef {
                    version: millivolt_tuner::PINNED_TUNER_VERSION.into(),
                    sha256: sha(bytes),
                },
                previous: None,
            },
        )
        .unwrap();
    }
}

impl Drop for H {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn outcome(m: &RealComponentManager) -> (bool, String) {
    let o = m.overview().last_outcome.expect("an outcome");
    (o.success, o.message)
}

fn assert_outcome(m: &RealComponentManager, success: bool) -> String {
    let (ok, msg) = outcome(m);
    assert_eq!(ok, success, "unexpected outcome: {msg}");
    msg
}

// ---------------------------------------------------------------------------
// Manifest: signature, tampering, anti-rollback
// ---------------------------------------------------------------------------

#[test]
fn refresh_accepts_signed_manifest_and_persists_it() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(3, &p);
    let ov = m.overview();
    let summary = ov.manifest.unwrap();
    assert_eq!(summary.manifest_version, 3);
    assert_eq!(summary.source, ManifestSource::Downloaded);
    assert!(summary.signing_key_is_dev);
    // Restart: the accepted manifest is reloaded from protected storage.
    assert_eq!(h.manager().overview().manifest.unwrap().manifest_version, 3);
}

#[test]
fn tampered_manifest_is_rejected() {
    let h = H::new();
    let p = payloads();
    let body = manifest_json(2, &p).into_bytes();
    let sig = h.key.sign(&body);
    let mut tampered = body;
    let pos = tampered.windows(6).position(|w| w == b"9.0.11").unwrap();
    tampered[pos + 5] = b'2'; // 9.0.12
    h.publish_raw(&tampered, &sig);
    let m = h.manager();
    m.start_refresh_manifest().unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("signature"), "{msg}");
    let ov = m.overview();
    assert!(ov.manifest.is_none());
    assert!(ov.manifest_error.is_some());
}

#[test]
fn manifest_signed_by_another_key_is_rejected() {
    let h = H::new();
    let p = payloads();
    let body = manifest_json(2, &p).into_bytes();
    let other = Key::new();
    h.publish_raw(&body, &other.sign(&body));
    let m = h.manager();
    m.start_refresh_manifest().unwrap();
    assert_outcome(&m, false);
    assert!(m.overview().manifest.is_none());
}

#[test]
fn manifest_rollback_is_refused_including_after_restart() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(5, &p);

    // Older, validly signed manifest.
    h.publish(4, &p);
    m.start_refresh_manifest().unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("rollback"), "{msg}");

    // Same version, different bytes.
    let body = manifest_json(5, &p).replace("2026-12-10T00:00:00Z", "2026-12-11T00:00:00Z");
    h.publish_raw(body.as_bytes(), &h.key.sign(body.as_bytes()));
    m.start_refresh_manifest().unwrap();
    assert_outcome(&m, false);

    // Same bytes again: harmless no-op.
    h.publish(5, &p);
    m.start_refresh_manifest().unwrap();
    assert_outcome(&m, true);

    // An older bundled manifest is not adopted after a restart.
    let bundled = h.root.join("bundled");
    std::fs::create_dir_all(&bundled).unwrap();
    let old = manifest_json(1, &p);
    std::fs::write(bundled.join("components-manifest.json"), &old).unwrap();
    std::fs::write(
        bundled.join("components-manifest.json.minisig"),
        h.key.sign(old.as_bytes()),
    )
    .unwrap();
    let restarted = h.manager_with_bundled(Some(bundled));
    assert_eq!(restarted.overview().manifest.unwrap().manifest_version, 5);
}

#[test]
fn newer_bundled_manifest_is_adopted_at_startup() {
    let h = H::new();
    let p = payloads();
    let bundled = h.root.join("bundled");
    std::fs::create_dir_all(&bundled).unwrap();
    let body = manifest_json(2, &p);
    std::fs::write(bundled.join("components-manifest.json"), &body).unwrap();
    std::fs::write(
        bundled.join("components-manifest.json.minisig"),
        h.key.sign(body.as_bytes()),
    )
    .unwrap();
    let m = h.manager_with_bundled(Some(bundled));
    let s = m.overview().manifest.unwrap();
    assert_eq!((s.manifest_version, s.source), (2, ManifestSource::Bundled));
}

#[test]
fn same_manifest_re_signed_with_new_keys_is_adopted_after_a_key_change() {
    // Seen 2026-12-10: the installed service had accepted v1 signed with the dev key; the release
    // build bundles the same v1 bytes signed with the release key and trusts only that key.
    let mut h = H::new();
    let p = payloads();
    let body = manifest_json(1, &p);
    let bundled = h.root.join("bundled");
    std::fs::create_dir_all(&bundled).unwrap();
    let bundle = |h: &H, body: &str| {
        std::fs::write(bundled.join("components-manifest.json"), body).unwrap();
        std::fs::write(
            bundled.join("components-manifest.json.minisig"),
            h.key.sign(body.as_bytes()),
        )
        .unwrap();
    };
    bundle(&h, &body);
    let m = h.manager_with_bundled(Some(bundled.clone()));
    assert_eq!(m.overview().manifest.unwrap().manifest_version, 1);

    h.key = Key::new();
    bundle(&h, &body);
    let m = h.manager_with_bundled(Some(bundled.clone()));
    let o = m.overview();
    let s = o.manifest.expect("the re-signed v1 is adopted");
    assert_eq!((s.manifest_version, s.source), (1, ManifestSource::Bundled));
    assert!(o.manifest_error.is_none(), "{:?}", o.manifest_error);
    // The stored signature was replaced, so the next start loads it without the bundle.
    let m = h.manager_with_bundled(None);
    assert_eq!(m.overview().manifest.unwrap().manifest_version, 1);

    // Different bytes with the same version are still refused (anti-rollback unchanged).
    let other = body.replace("2026-12-10T00:00:00Z", "2026-12-11T00:00:00Z");
    assert_ne!(other, body);
    h.key = Key::new();
    bundle(&h, &other);
    let m = h.manager_with_bundled(Some(bundled.clone()));
    assert!(m.overview().manifest.is_none());
}

#[test]
fn manifest_hosted_on_disallowed_host_is_never_fetched() {
    let h = H::new();
    // The release URL redirects somewhere off the allowlist.
    h.http
        .route(SIG_URL, Route::Redirect("https://evil.example/sig".into()));
    let m = h.manager();
    m.start_refresh_manifest().unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("allowlist"), "{msg}");
    assert!(
        h.http
            .requests()
            .iter()
            .all(|u| !u.contains("evil.example"))
    );
}

// ---------------------------------------------------------------------------
// Downloads: SHA-256 and host allowlist
// ---------------------------------------------------------------------------

#[test]
fn bad_sha256_download_is_discarded_and_nothing_is_installed() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    // Serve different bytes of the same length for the tuner.
    let mut evil = p.tuner;
    evil[0] ^= 0xFF;
    h.http.route(
        "https://release-assets.githubusercontent.com/asset/tuner?sig=a%2Bb",
        Route::Body(evil),
    );
    m.start_install(ComponentId::SimpleNvidiaUndervolt).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("SHA-256 mismatch"), "{msg}");
    let staging = h.root.join("downloads/simple-nvidia-undervolt/9.0.11");
    assert!(!staging.join("simple-nvidia-undervolt.exe").exists());
    assert!(!staging.join("simple-nvidia-undervolt.exe.part").exists());
    assert!(!millivolt_tuner::active_record_path(&h.root).exists());
    assert!(h.smoke.calls.lock().unwrap().is_empty());
}

#[test]
fn wrong_size_download_is_rejected() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    let mut longer = p.tuner;
    longer.push(b'!');
    h.http.route(
        "https://release-assets.githubusercontent.com/asset/tuner?sig=a%2Bb",
        Route::Body(longer),
    );
    m.start_install(ComponentId::SimpleNvidiaUndervolt).unwrap();
    assert_outcome(&m, false);
    assert!(!millivolt_tuner::active_record_path(&h.root).exists());
}

#[test]
fn redirect_to_disallowed_host_is_refused() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    h.http.route(
        "https://github.com/vuplea/snu/releases/download/v9.0.11/simple-nvidia-undervolt.exe",
        Route::Redirect("https://evil.example/simple-nvidia-undervolt.exe".into()),
    );
    h.http.route(
        "https://evil.example/simple-nvidia-undervolt.exe",
        Route::Body(p.tuner),
    );
    m.start_install(ComponentId::SimpleNvidiaUndervolt).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("redirect"), "{msg}");
    assert!(
        h.http
            .requests()
            .iter()
            .all(|u| !u.contains("evil.example"))
    );
    assert!(!millivolt_tuner::active_record_path(&h.root).exists());
}

#[test]
fn http_error_status_fails_cleanly() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    h.http.route(
        "https://release-assets.githubusercontent.com/asset/tuner?sig=a%2Bb",
        Route::Status(503),
    );
    m.start_install(ComponentId::SimpleNvidiaUndervolt).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("503"), "{msg}");
}

#[test]
fn insecure_storage_blocks_installs() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    *h.fs.insecure.lock().unwrap() = Some("Users can write".into());
    m.start_install(ComponentId::SimpleNvidiaUndervolt).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("insecure"), "{msg}");
}

// ---------------------------------------------------------------------------
// Tuner: swap, smoke test, rollback
// ---------------------------------------------------------------------------

#[test]
fn tuner_install_swaps_active_record_and_keeps_previous() {
    let h = H::new();
    let p = payloads();
    h.stage_pinned_tuner();
    let m = h.refreshed(1, &p);
    let before = m.overview();
    assert_eq!(
        before
            .status(ComponentId::SimpleNvidiaUndervolt)
            .unwrap()
            .state,
        ComponentState::UpdateAvailable
    );
    m.start_install(ComponentId::SimpleNvidiaUndervolt).unwrap();
    assert_outcome(&m, true);
    let resolved = millivolt_tuner::resolve_active_tuner(&h.root);
    assert_eq!(resolved.version, "9.0.11");
    assert_eq!(resolved.sha256, sha(&p.tuner));
    let dir = resolved.exe.parent().unwrap();
    let evidence = verify_signed_manifest_with_any(
        &std::fs::read(dir.join("manifest.json")).unwrap(),
        &std::fs::read_to_string(dir.join("manifest.json.minisig")).unwrap(),
        &[h.key.public()],
    )
    .unwrap();
    let entry = evidence.entry(ComponentId::SimpleNvidiaUndervolt).unwrap();
    assert_eq!(entry.version, resolved.version);
    assert_eq!(entry.artifacts[0].sha256, resolved.sha256);
    let row = m.overview();
    let row = row.status(ComponentId::SimpleNvidiaUndervolt).unwrap();
    assert_eq!(row.state, ComponentState::UpToDate);
    assert_eq!(
        row.rollback_version.as_deref(),
        Some(millivolt_tuner::PINNED_TUNER_VERSION)
    );

    m.start_rollback(ComponentId::SimpleNvidiaUndervolt)
        .unwrap();
    assert_outcome(&m, true);
    assert_eq!(
        millivolt_tuner::resolve_active_tuner(&h.root).version,
        millivolt_tuner::PINNED_TUNER_VERSION
    );
}

#[test]
fn tuner_smoke_failure_keeps_previous_version_active() {
    let h = H::new();
    let p = payloads();
    h.stage_pinned_tuner();
    let m = h.refreshed(1, &p);
    *h.smoke.fail.lock().unwrap() = Some("NVAPI error".into());
    m.start_install(ComponentId::SimpleNvidiaUndervolt).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("previous version stays active"), "{msg}");
    assert_eq!(
        millivolt_tuner::resolve_active_tuner(&h.root).version,
        millivolt_tuner::PINNED_TUNER_VERSION
    );
    assert!(!h.root.join("tuner/9.0.11").exists());
}

#[test]
fn rollback_without_previous_version_fails() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    m.start_rollback(ComponentId::SimpleNvidiaUndervolt)
        .unwrap();
    assert_outcome(&m, false);
}

// ---------------------------------------------------------------------------
// PawnIO modules: extraction, smoke failure rollback
// ---------------------------------------------------------------------------

#[test]
fn modules_install_extracts_only_listed_files_and_records_hashes() {
    let h = H::new();
    let p = payloads();
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PawnIoModules).unwrap();
    assert_outcome(&m, true);
    let dir = h.root.join("pawnio-modules");
    assert_eq!(
        std::fs::read(dir.join("AMDFamily17.bin")).unwrap(),
        p.module_bin
    );
    assert!(!dir.join("Evil.bin").exists());
    assert_eq!(
        records::vetted_module_sha256(&h.root, "AMDFamily17.bin"),
        Some(sha(&p.module_bin))
    );
    assert_eq!(h.dependants.suspended.load(Ordering::SeqCst), 1);
    assert!(h.dependants.resumed.load(Ordering::SeqCst) >= 1);
}

#[test]
fn modules_smoke_failure_restores_previous_files() {
    let h = H::new();
    let p = payloads();
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    let dir = h.root.join("pawnio-modules");
    std::fs::create_dir_all(&dir).unwrap();
    // Pretend a previous vetted set is active via a record.
    std::fs::write(dir.join("AMDFamily17.bin"), b"old-module").unwrap();
    let mut files = BTreeMap::new();
    files.insert("AMDFamily17.bin".to_string(), sha(b"old-module"));
    std::fs::create_dir_all(records::components_state_dir(&h.root)).unwrap();
    records::save_modules_record(
        &h.root,
        &ModulesRecord {
            schema_version: 1,
            active: ModuleSet {
                version: "0.2.12".into(),
                files,
            },
            previous: None,
        },
    )
    .unwrap();
    let m = h.refreshed(1, &p);
    *h.dependants.sensor_smoke_fail.lock().unwrap() = Some("module rejected".into());
    m.start_install(ComponentId::PawnIoModules).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("rolled back"), "{msg}");
    assert_eq!(
        std::fs::read(dir.join("AMDFamily17.bin")).unwrap(),
        b"old-module"
    );
    assert_eq!(
        records::vetted_module_sha256(&h.root, "AMDFamily17.bin"),
        Some(sha(b"old-module"))
    );
}

fn module_set(version: &str, content: &[u8]) -> ModuleSet {
    let mut files = BTreeMap::new();
    files.insert("AMDFamily17.bin".to_string(), sha(content));
    ModuleSet {
        version: version.into(),
        files,
    }
}

#[test]
fn reinstalling_the_active_module_version_keeps_the_real_previous_version() {
    let h = H::new();
    let p = payloads();
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    // 0.2.13 is active (damaged copy, so a repair reinstalls it); 0.2.12 is kept for rollback.
    let dir = h.root.join("pawnio-modules");
    let prev = h.root.join("pawnio-modules-previous");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&prev).unwrap();
    std::fs::write(dir.join("AMDFamily17.bin"), b"damaged-0.2.13").unwrap();
    std::fs::write(prev.join("AMDFamily17.bin"), b"module-0.2.12").unwrap();
    std::fs::create_dir_all(records::components_state_dir(&h.root)).unwrap();
    records::save_modules_record(
        &h.root,
        &ModulesRecord {
            schema_version: 1,
            active: module_set("0.2.13", b"damaged-0.2.13"),
            previous: Some(module_set("0.2.12", b"module-0.2.12")),
        },
    )
    .unwrap();
    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PawnIoModules).unwrap();
    assert_outcome(&m, true);
    assert_eq!(
        std::fs::read(dir.join("AMDFamily17.bin")).unwrap(),
        p.module_bin
    );
    assert_eq!(
        std::fs::read(prev.join("AMDFamily17.bin")).unwrap(),
        b"module-0.2.12"
    );
    assert!(!h.root.join("pawnio-modules-reinstall").exists());
    let ov = m.overview();
    assert_eq!(
        ov.status(ComponentId::PawnIoModules)
            .unwrap()
            .rollback_version
            .as_deref(),
        Some("0.2.12")
    );
}

#[test]
fn a_record_naming_the_active_module_version_as_previous_offers_no_rollback() {
    let h = H::new();
    let p = payloads();
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    let dir = h.root.join("pawnio-modules");
    let prev = h.root.join("pawnio-modules-previous");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&prev).unwrap();
    std::fs::write(dir.join("AMDFamily17.bin"), b"module-0.2.12").unwrap();
    std::fs::write(prev.join("AMDFamily17.bin"), b"module-0.2.12").unwrap();
    std::fs::create_dir_all(records::components_state_dir(&h.root)).unwrap();
    // Written by earlier builds when 0.2.12 was installed over the 0.2.12 files from setup.
    records::save_modules_record(
        &h.root,
        &ModulesRecord {
            schema_version: 1,
            active: module_set("0.2.12", b"module-0.2.12"),
            previous: Some(module_set("0.2.12", b"module-0.2.12")),
        },
    )
    .unwrap();
    let m = h.refreshed(1, &p);
    assert!(
        m.overview()
            .status(ComponentId::PawnIoModules)
            .unwrap()
            .rollback_version
            .is_none()
    );
    m.start_rollback(ComponentId::PawnIoModules).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("no previous"), "{msg}");
}

// ---------------------------------------------------------------------------
// Install PawnIO CPU sensors (driver, then modules)
// ---------------------------------------------------------------------------

/// The PawnIO setup "installs" the driver: the uninstall key appears.
fn setup_installs_driver(h: &H) {
    let probe = h.probe.clone();
    *h.installer.on_run.lock().unwrap() = Some(Box::new(move || {
        *probe.pawnio.lock().unwrap() = Some("2.3.0.0".into());
    }));
}

#[test]
fn cpu_sensors_install_the_driver_then_the_modules() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    setup_installs_driver(&h);
    m.start_install_cpu_sensors().unwrap();
    let msg = assert_outcome(&m, true);
    assert!(msg.contains("Installed PawnIO 2.3.0"), "{msg}");
    assert!(msg.contains("0.2.13"), "{msg}");
    assert_eq!(h.installer.calls.lock().unwrap().len(), 1);
    assert!(records::modules_record_path(&h.root).exists());
    let ov = m.overview();
    assert!(!ov.cpu_sensors_after_restart);
    let outcome = ov.last_outcome.unwrap();
    assert_eq!(outcome.operation, ComponentOperation::InstallCpuSensors);
    assert_eq!(outcome.component, Some(ComponentId::PawnIoModules));
}

#[test]
fn cpu_sensors_keep_a_working_driver_of_any_version() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    m.start_install_cpu_sensors().unwrap();
    assert_outcome(&m, true);
    assert!(h.installer.calls.lock().unwrap().is_empty());
    assert!(records::modules_record_path(&h.root).exists());
}

#[test]
fn cpu_sensors_with_a_working_driver_ignore_the_driver_entry() {
    let h = H::new();
    let p = payloads();
    // Only the driver entry needs a newer Millivolt: the working driver stays, so the
    // modules still install.
    let body = manifest_json(1, &p).replacen(
        r#""id": "pawn_io_driver", "version": "2.3.0","#,
        r#""id": "pawn_io_driver", "version": "2.3.0", "min_millivolt_version": "99.0.0","#,
        1,
    );
    assert!(body.contains("99.0.0"));
    h.publish_raw(body.as_bytes(), &h.key.sign(body.as_bytes()));
    h.serve_artifacts(&p);
    let m = h.manager();
    m.start_refresh_manifest().unwrap();
    assert_outcome(&m, true);
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    m.start_install_cpu_sensors().unwrap();
    assert_outcome(&m, true);
    assert!(records::modules_record_path(&h.root).exists());
    // Without a working driver the entry counts, and the install is refused up front.
    *h.probe.pawnio.lock().unwrap() = None;
    let err = m.start_install_cpu_sensors().unwrap_err();
    assert!(err.to_string().contains("requires Millivolt"), "{err}");
}

#[test]
fn cpu_sensors_modules_wait_for_the_restart_and_then_install() {
    let h = H::new();
    let p = payloads();
    *h.probe.boot_unix_s.lock().unwrap() = 1_765_300_000;
    let m = h.refreshed(1, &p);
    setup_installs_driver(&h);
    // The setup wants a restart; the driver doesn't run until then.
    h.installer.exit_codes.lock().unwrap().push(3010);
    h.probe.services_down.lock().unwrap().push("PawnIO".into());
    m.start_install_cpu_sensors().unwrap();
    let msg = assert_outcome(&m, true);
    assert!(msg.contains("after the restart"), "{msg}");
    assert!(m.overview().cpu_sensors_after_restart);
    assert!(!records::modules_record_path(&h.root).exists());
    // Windows hasn't restarted yet.
    assert!(!m.resume_pending_install());

    // After the restart the driver runs, and the service's first check installs the modules.
    *h.probe.boot_unix_s.lock().unwrap() = 1_765_320_000;
    h.probe.services_down.lock().unwrap().clear();
    let m = h.manager();
    assert!(m.overview().cpu_sensors_after_restart);
    assert!(m.resume_pending_install());
    let msg = assert_outcome(&m, true);
    assert!(msg.contains("0.2.13"), "{msg}");
    assert!(records::modules_record_path(&h.root).exists());
    assert!(!m.overview().cpu_sensors_after_restart);
    assert!(!records::cpu_sensors_pending_path(&h.root).exists());
    // The driver isn't installed a second time.
    assert_eq!(h.installer.calls.lock().unwrap().len(), 1);
    assert!(!m.resume_pending_install());
}

#[test]
fn cpu_sensors_wait_through_a_service_restart_and_give_up_after_a_failed_restart() {
    let h = H::new();
    let p = payloads();
    *h.probe.boot_unix_s.lock().unwrap() = 1_765_300_000;
    let m = h.refreshed(1, &p);
    setup_installs_driver(&h);
    h.installer.exit_codes.lock().unwrap().push(3010);
    h.probe.services_down.lock().unwrap().push("PawnIO".into());
    m.start_install_cpu_sensors().unwrap();
    assert_outcome(&m, true);

    // The service restarts (an update) before Windows does: still waiting.
    let m = h.manager();
    assert!(!m.resume_pending_install());
    assert!(m.overview().cpu_sensors_after_restart);

    // Windows restarted, but the driver still doesn't run: give up and say why.
    *h.probe.boot_unix_s.lock().unwrap() = 1_765_320_000;
    let m = h.manager();
    assert!(!m.resume_pending_install());
    let ov = m.overview();
    assert!(!ov.cpu_sensors_after_restart);
    let outcome = ov.last_outcome.unwrap();
    assert!(!outcome.success);
    assert!(
        outcome.message.contains("isn't working after the restart"),
        "{}",
        outcome.message
    );
    assert!(!records::cpu_sensors_pending_path(&h.root).exists());
}

#[test]
fn removing_pawnio_forgets_a_waiting_cpu_sensors_install() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    setup_installs_driver(&h);
    h.installer.exit_codes.lock().unwrap().push(3010);
    h.probe.services_down.lock().unwrap().push("PawnIO".into());
    m.start_install_cpu_sensors().unwrap();
    assert!(m.overview().cpu_sensors_after_restart);
    // Now the setup uninstalls.
    let probe = h.probe.clone();
    *h.installer.on_run.lock().unwrap() = Some(Box::new(move || {
        *probe.pawnio.lock().unwrap() = None;
    }));
    m.start_remove(ComponentId::PawnIoDriver).unwrap();
    assert_outcome(&m, true);
    assert!(!m.overview().cpu_sensors_after_restart);
    assert!(!records::cpu_sensors_pending_path(&h.root).exists());
}

#[test]
fn modules_require_the_driver() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PawnIoModules).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("PawnIO driver"), "{msg}");
}

// ---------------------------------------------------------------------------
// Installer-based components
// ---------------------------------------------------------------------------

#[test]
fn pawnio_driver_uses_verified_switches_and_flags_reboot() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    h.installer.exit_codes.lock().unwrap().push(3010);
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, true);
    assert!(msg.contains("restart"), "{msg}");
    assert!(m.pending_reboot());
    let calls = h.installer.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0]
            .0
            .ends_with("downloads/pawnio-driver/2.3.0/PawnIO_setup.exe")
    );
    assert_eq!(
        calls[0].1,
        vec!["-install".to_string(), "-silent".to_string()]
    );
    assert_eq!(h.dependants.suspended.load(Ordering::SeqCst), 1);
    assert_eq!(h.dependants.resumed.load(Ordering::SeqCst), 1);
    // Authenticode checked at staging and again right before launch.
    assert!(h.auth.calls.load(Ordering::SeqCst) >= 2);
}

#[test]
fn pawnio_same_version_already_working_skips_setup() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    // The uninstall key's DisplayVersion has four parts.
    *h.probe.pawnio.lock().unwrap() = Some("2.3.0.0".into());
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, true);
    assert!(msg.contains("already installed"), "{msg}");
    assert!(h.installer.calls.lock().unwrap().is_empty());
    assert_eq!(h.dependants.suspended.load(Ordering::SeqCst), 0);
    assert!(!m.pending_reboot());
}

#[test]
fn pawnio_same_version_not_running_still_runs_setup_as_repair() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    *h.probe.pawnio.lock().unwrap() = Some("2.3.0.0".into());
    h.probe
        .services_down
        .lock()
        .unwrap()
        .push(PAWNIO_SERVICE_NAME.into());
    pawnio_versions_after_runs(&h, &[None, Some("2.3.0.0")]);
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    // The mocked driver service stays down, so the repair fails its check; setup did run, as an
    // uninstall and an install, because setup refuses `-install` over an installed version.
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("failed its check"), "{msg}");
    let calls = h.installer.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].1, ["-uninstall", "-silent"]);
    assert_eq!(calls[1].1, ["-install", "-silent"]);
}

/// Each installer run leaves the next listed PawnIO version installed (`None`: uninstalled).
fn pawnio_versions_after_runs(h: &H, versions: &[Option<&str>]) {
    let probe = h.probe.clone();
    let queue = Mutex::new(
        versions
            .iter()
            .map(|v| v.map(str::to_string))
            .collect::<Vec<_>>(),
    );
    *h.installer.on_run.lock().unwrap() = Some(Box::new(move || {
        let mut queue = queue.lock().unwrap();
        if !queue.is_empty() {
            *probe.pawnio.lock().unwrap() = queue.remove(0);
        }
    }));
}

#[test]
fn pawnio_setup_exit_183_is_explained() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    // No uninstall entry, yet setup finds PawnIO installed.
    h.installer.exit_codes.lock().unwrap().push(183);
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("unknown is already installed"), "{msg}");
    assert!(msg.contains("Apps & features"), "{msg}");
    assert_eq!(h.dependants.resumed.load(Ordering::SeqCst), 1);
}

#[test]
fn pawnio_update_from_another_apps_older_version_uninstalls_first() {
    // Seen live 2026-12-18: Fan Control's PawnIO 2.0.1 made the 2.2.0 setup exit 183.
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    *h.probe.pawnio.lock().unwrap() = Some("2.0.1.0".into());
    pawnio_versions_after_runs(&h, &[None, Some("2.3.0.0")]);
    h.installer.exit_codes.lock().unwrap().extend([0, 3010]);
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, true);
    assert_eq!(
        msg,
        "Updated PawnIO 2.0.1 to 2.3.0; restart Windows to finish"
    );
    assert!(m.pending_reboot());
    let calls = h.installer.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    for (call, action) in calls.iter().zip(["-uninstall", "-install"]) {
        assert!(
            call.0
                .ends_with("downloads/pawnio-driver/2.3.0/PawnIO_setup.exe")
        );
        assert_eq!(call.1, [action, "-silent"]);
    }
    assert_eq!(h.dependants.suspended.load(Ordering::SeqCst), 1);
    assert_eq!(h.dependants.resumed.load(Ordering::SeqCst), 1);
}

#[test]
fn pawnio_update_without_a_restart_runs_the_driver_check() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    pawnio_versions_after_runs(&h, &[None, Some("2.3.0.0")]);
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, true);
    assert_eq!(msg, "Updated PawnIO 2.2.0 to 2.3.0");
    assert!(!m.pending_reboot());
}

#[test]
fn pawnio_newer_than_vetted_is_never_downgraded() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    *h.probe.pawnio.lock().unwrap() = Some("2.4.0.0".into());
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("PawnIO 2.4.0 is installed"), "{msg}");
    assert!(h.installer.calls.lock().unwrap().is_empty());
    assert_eq!(h.dependants.suspended.load(Ordering::SeqCst), 0);
}

#[test]
fn pawnio_update_stops_when_the_old_version_stays_installed() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    *h.probe.pawnio.lock().unwrap() = Some("2.0.1.0".into());

    // Exit 0, but still listed: never run `-install` into a certain exit 183.
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("PawnIO 2.0.1 is still installed"), "{msg}");
    assert_eq!(h.installer.calls.lock().unwrap().len(), 1);

    // A restart finishes the removal: ask for it, then the install.
    h.installer.exit_codes.lock().unwrap().push(3010);
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(
        msg.contains("Restart Windows, then install PawnIO 2.3.0"),
        "{msg}"
    );
    assert!(m.pending_reboot());
    assert_eq!(h.installer.calls.lock().unwrap().len(), 2);
    assert_eq!(h.dependants.resumed.load(Ordering::SeqCst), 2);
}

#[test]
fn pawnio_update_reports_a_failed_install_after_the_removal() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    *h.probe.pawnio.lock().unwrap() = Some("2.0.1.0".into());
    pawnio_versions_after_runs(&h, &[None, None]);
    h.installer.exit_codes.lock().unwrap().extend([0, 1603]);
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(
        msg.contains("PawnIO 2.0.1 was removed, but PawnIO 2.3.0 didn't install"),
        "{msg}"
    );
    assert!(msg.contains("exited with code 1603"), "{msg}");
    assert_eq!(h.dependants.resumed.load(Ordering::SeqCst), 1);
}

#[test]
fn pawnio_rollback_uninstalls_with_the_installed_versions_setup_first() {
    let h = H::new();
    let p = payloads();
    // Previous vetted install (2.2.0) recorded with its kept setup.
    let prev_dir = h.root.join("downloads/pawnio-driver/2.2.0");
    std::fs::create_dir_all(&prev_dir).unwrap();
    std::fs::write(prev_dir.join("PawnIO_setup.exe"), b"old-setup").unwrap();
    std::fs::create_dir_all(records::components_state_dir(&h.root)).unwrap();
    let mut rec = records::InstallersRecord::default();
    rec.pawnio_driver.current = Some(InstallerRef {
        version: "2.2.0".into(),
        file: "PawnIO_setup.exe".into(),
        sha256: sha(b"old-setup"),
        authenticode_publisher: Some("namazso.eu".into()),
    });
    records::save_installers_record(&h.root, &rec).unwrap();
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    pawnio_versions_after_runs(&h, &[None, Some("2.3.0.0"), None, Some("2.2.0.0")]);

    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    assert_outcome(&m, true);
    m.start_rollback(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, true);
    assert!(msg.contains("Rolled back PawnIO to 2.2.0"), "{msg}");
    let calls = h.installer.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 4);
    // The installed 2.3.0's own setup removes it, then the kept 2.2.0 setup installs.
    assert!(
        calls[2]
            .0
            .ends_with("downloads/pawnio-driver/2.3.0/PawnIO_setup.exe")
    );
    assert_eq!(calls[2].1, ["-uninstall", "-silent"]);
    assert!(
        calls[3]
            .0
            .ends_with("downloads/pawnio-driver/2.2.0/PawnIO_setup.exe")
    );
    assert_eq!(calls[3].1, ["-install", "-silent"]);
}

#[test]
fn unpublished_manifest_404_keeps_bundled_list_with_clear_message() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    h.http.route(SIG_URL, Route::Status(404));
    m.start_refresh_manifest().unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("no signed list yet"), "{msg}");
    assert!(msg.contains("HTTP 404"), "{msg}");
    // The previously accepted manifest stays in effect.
    assert!(m.overview().manifest.is_some());
}

#[test]
fn authenticode_publisher_mismatch_blocks_installer() {
    let h = H::new();
    let p = payloads();
    h.auth
        .signers
        .lock()
        .unwrap()
        .insert("PawnIO_setup.exe".into(), "Totally Legit Ltd".into());
    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("expected 'namazso.eu'"), "{msg}");
    assert!(h.installer.calls.lock().unwrap().is_empty());
}

#[test]
fn installer_failure_exit_code_is_reported() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    h.installer.exit_codes.lock().unwrap().push(1603);
    m.start_install(ComponentId::PresentMonService).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("1603"), "{msg}");
}

#[test]
fn presentmon_install_then_manual_rollback_uninstalls_first() {
    let h = H::new();
    let p = payloads();
    // Previous vetted install (2.6.1) recorded with its kept MSI.
    let prev_dir = h.root.join("downloads/presentmon-service/2.6.1");
    std::fs::create_dir_all(&prev_dir).unwrap();
    std::fs::write(prev_dir.join("PresentMon-v2.6.1.msi"), b"old-msi").unwrap();
    h.auth
        .signers
        .lock()
        .unwrap()
        .insert("PresentMon-v2.6.1.msi".into(), "Intel Corporation".into());
    std::fs::create_dir_all(records::components_state_dir(&h.root)).unwrap();
    let mut rec = records::InstallersRecord::default();
    rec.presentmon_service.current = Some(InstallerRef {
        version: "2.6.1".into(),
        file: "PresentMon-v2.6.1.msi".into(),
        sha256: sha(b"old-msi"),
        authenticode_publisher: Some("Intel Corporation".into()),
    });
    records::save_installers_record(&h.root, &rec).unwrap();
    *h.probe.presentmon.lock().unwrap() = Some(PresentMonInstall {
        version: "2.6.1.0".into(),
        product_code: "{7D3635BD-4731-4157-A8CB-EFB02E029522}".into(),
    });

    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PresentMonService).unwrap();
    assert_outcome(&m, true);
    {
        let calls = h.installer.calls.lock().unwrap();
        assert_eq!(
            calls[0].0,
            PathBuf::from(r"C:\Windows\System32\msiexec.exe")
        );
        assert_eq!(calls[0].1[0], "/i");
        assert_eq!(&calls[0].1[2..], ["/qn", "/norestart"]);
    }
    assert_eq!(
        m.overview()
            .status(ComponentId::PresentMonService)
            .unwrap()
            .rollback_version
            .as_deref(),
        Some("2.6.1")
    );

    m.start_rollback(ComponentId::PresentMonService).unwrap();
    assert_outcome(&m, true);
    let calls = h.installer.calls.lock().unwrap().clone();
    assert_eq!(
        calls[1].1,
        vec![
            "/x".to_string(),
            "{7D3635BD-4731-4157-A8CB-EFB02E029522}".into(),
            "/qn".into(),
            "/norestart".into()
        ]
    );
    assert_eq!(calls[2].1[0], "/i");
    assert!(calls[2].1[1].ends_with("PresentMon-v2.6.1.msi"));
}

#[test]
fn presentmon_service_down_after_install_is_unhealthy() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    h.probe
        .services_down
        .lock()
        .unwrap()
        .push("PresentMonSharedService".into());
    *h.probe.presentmon.lock().unwrap() = Some(PresentMonInstall {
        version: "2.7.0".into(),
        product_code: "{7D3635BD-4731-4157-A8CB-EFB02E029522}".into(),
    });
    m.start_install(ComponentId::PresentMonService).unwrap();
    assert_outcome(&m, false);
    assert!(matches!(
        m.overview()
            .status(ComponentId::PresentMonService)
            .unwrap()
            .state,
        ComponentState::Unhealthy { .. }
    ));
}

#[test]
fn app_installer_is_staged_for_the_desktop_not_executed() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    assert_eq!(
        m.overview()
            .status(ComponentId::MillivoltApp)
            .unwrap()
            .state,
        ComponentState::UpdateAvailable
    );
    m.start_install(ComponentId::MillivoltApp).unwrap();
    assert_outcome(&m, true);
    let staged = m.overview().staged_app_installer.expect("staged");
    assert_eq!(staged.version, "0.2.0");
    assert_eq!(staged.sha256, sha(&p.app_setup));
    assert!(Path::new(&staged.path).is_file());
    assert!(h.installer.calls.lock().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// Request validation and concurrency
// ---------------------------------------------------------------------------

#[test]
fn stream_deck_plugin_is_not_service_managed() {
    let h = H::new();
    let m = h.manager();
    assert_eq!(
        m.start_install(ComponentId::StreamDeckPlugin),
        Err(ServiceError::ComponentNotServiceManaged {
            component: ComponentId::StreamDeckPlugin
        })
    );
    assert_eq!(
        m.overview()
            .status(ComponentId::StreamDeckPlugin)
            .unwrap()
            .state,
        ComponentState::ManagedByDesktop
    );
}

#[test]
fn install_without_manifest_or_on_old_millivolt_is_refused() {
    let mut h = H::new();
    let m = h.manager();
    assert!(matches!(
        m.start_install(ComponentId::PawnIoDriver),
        Err(ServiceError::ComponentFailed { .. })
    ));
    let p = payloads();
    h.running_version = "0.0.5".into();
    let m = h.refreshed(1, &p);
    let err = m.start_install(ComponentId::PawnIoDriver).unwrap_err();
    assert!(err.to_string().contains("requires Millivolt"), "{err}");
}

#[test]
fn second_operation_while_busy_is_rejected() {
    let mut h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    h.synchronous = false;
    let m_async = h.manager();
    drop(m);
    let (tx, rx) = std::sync::mpsc::channel();
    *h.http.gate.lock().unwrap() = Some(rx);
    m_async
        .start_install(ComponentId::SimpleNvidiaUndervolt)
        .unwrap();
    let activity = m_async.activity().expect("running");
    assert_eq!(activity.phase, InstallPhase::Downloading);
    assert_eq!(
        m_async.start_install(ComponentId::PawnIoDriver),
        Err(ServiceError::ComponentBusy)
    );
    assert_eq!(
        m_async.start_refresh_manifest(),
        Err(ServiceError::ComponentBusy)
    );
    tx.send(()).unwrap();
    for _ in 0..500 {
        if m_async.activity().is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(m_async.activity().is_none());
    assert!(outcome(&m_async).0);
}

#[test]
fn msi_product_code_validation() {
    assert!(is_msi_product_code(
        "{7D3635BD-4731-4157-A8CB-EFB02E029522}"
    ));
    assert!(!is_msi_product_code(
        "{7D3635BD-4731-4157-A8CB-EFB02E02952}"
    ));
    assert!(!is_msi_product_code("7D3635BD-4731-4157-A8CB-EFB02E029522"));
    assert!(!is_msi_product_code(
        "{7D3635BD-4731-4157-A8CB-EFB02E02952\"} /evil"
    ));
}

// ---------------------------------------------------------------------------
// Automatic checks and updates
// ---------------------------------------------------------------------------

#[test]
fn auto_update_installs_tuner_and_modules_and_stages_app_after_a_check() {
    let mut h = H::new();
    h.auto_update = Some(true);
    let p = payloads();
    h.stage_pinned_tuner();
    // PawnIO 2.2.0 is installed (2.3.0 is vetted) with an older vetted module set.
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    let mut files = BTreeMap::new();
    files.insert("AMDFamily17.bin".to_string(), sha(b"old-module"));
    std::fs::create_dir_all(h.root.join("pawnio-modules")).unwrap();
    std::fs::write(h.root.join("pawnio-modules/AMDFamily17.bin"), b"old-module").unwrap();
    records::save_modules_record(
        &h.root,
        &ModulesRecord {
            schema_version: 1,
            active: ModuleSet {
                version: "0.2.12".into(),
                files,
            },
            previous: None,
        },
    )
    .unwrap();

    h.publish(1, &p);
    let m = h.manager();
    assert!(m.check_if_due());

    assert_eq!(
        millivolt_tuner::resolve_active_tuner(&h.root).version,
        "9.0.11"
    );
    assert_eq!(
        records::vetted_module_sha256(&h.root, "AMDFamily17.bin"),
        Some(sha(&p.module_bin))
    );
    let ov = m.overview();
    assert_eq!(
        ov.staged_app_installer.as_ref().map(|a| a.version.as_str()),
        Some("0.2.0")
    );
    // PresentMon and the PawnIO driver wait for a click; nothing was executed.
    assert!(h.installer.calls.lock().unwrap().is_empty());
    assert_eq!(
        ov.status(ComponentId::PawnIoDriver).unwrap().state,
        ComponentState::UpdateAvailable
    );
    let msg = assert_outcome(&m, true);
    assert!(msg.starts_with("Updated automatically"), "{msg}");
    // The app installer and the driver are what is left for the user.
    assert!(ov.updates_waiting() >= 2, "{ov:?}");
    assert!(ov.last_checked_unix_s.is_some());
}

#[test]
fn auto_update_leaves_a_rolled_back_version_alone_until_installed_by_hand() {
    let mut h = H::new();
    h.auto_update = Some(true);
    let p = payloads();
    h.stage_pinned_tuner();
    h.publish(1, &p);
    let m = h.manager();
    assert!(m.check_if_due());
    assert_eq!(
        millivolt_tuner::resolve_active_tuner(&h.root).version,
        "9.0.11"
    );

    m.start_rollback(ComponentId::SimpleNvidiaUndervolt)
        .unwrap();
    assert_outcome(&m, true);
    let pinned = millivolt_tuner::PINNED_TUNER_VERSION;
    assert_eq!(
        millivolt_tuner::resolve_active_tuner(&h.root).version,
        pinned
    );

    // The next check (also after a service restart) keeps the user's choice.
    m.start_refresh_manifest().unwrap();
    assert_eq!(
        millivolt_tuner::resolve_active_tuner(&h.root).version,
        pinned
    );
    h.auto_update = None;
    let m = h.manager();
    assert!(m.check_if_due());
    assert_eq!(
        millivolt_tuner::resolve_active_tuner(&h.root).version,
        pinned
    );
    assert_eq!(
        m.overview()
            .status(ComponentId::SimpleNvidiaUndervolt)
            .unwrap()
            .state,
        ComponentState::UpdateAvailable,
        "still offered for a click"
    );

    // Installing by hand takes the decline back.
    m.start_install(ComponentId::SimpleNvidiaUndervolt).unwrap();
    assert_outcome(&m, true);
    assert!(records::load_settings(&h.root).0.declined.is_empty());
}

#[test]
fn auto_update_skips_components_that_are_not_installed() {
    let mut h = H::new();
    h.auto_update = Some(true);
    let p = payloads();
    // Driver installed, but no module set yet and no tuner staged.
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    h.publish(1, &p);
    let m = h.manager();
    assert!(m.check_if_due());
    assert!(!h.root.join("pawnio-modules/AMDFamily17.bin").exists());
    assert!(!h.root.join("tuner/9.0.11").exists());
}

#[test]
fn auto_update_uses_the_accepted_list_when_the_check_fails() {
    let h = H::new();
    let p = payloads();
    h.stage_pinned_tuner();
    // v1 accepted earlier (auto-update off then); GitHub now has nothing (404), but v1 still
    // vets 9.0.11 and the user has since turned auto-update on.
    let m = h.refreshed(1, &p);
    h.http.route(MANIFEST_URL, Route::Status(404));
    h.http.route(SIG_URL, Route::Status(404));
    m.set_auto_update(true).unwrap();
    m.start_refresh_manifest().unwrap();
    assert_eq!(
        millivolt_tuner::resolve_active_tuner(&h.root).version,
        "9.0.11"
    );
    let ov = m.overview();
    assert!(
        ov.manifest_error.is_some(),
        "the failed check stays visible"
    );
    assert!(
        ov.last_checked_unix_s.is_some(),
        "kept from the earlier success"
    );
}

#[test]
fn auto_update_off_makes_no_automatic_check() {
    let h = H::new();
    let p = payloads();
    h.publish(1, &p);
    let m = h.manager();
    assert!(!m.overview().auto_update);
    assert!(
        !m.check_if_due(),
        "no automatic check while the switch is off"
    );
    assert!(h.http.requests().is_empty(), "GitHub was not contacted");
    assert!(m.overview().last_outcome.is_none());
}

#[test]
fn auto_update_off_installs_nothing_after_a_manual_check() {
    let h = H::new();
    let p = payloads();
    h.stage_pinned_tuner();
    h.publish(1, &p);
    let m = h.manager();
    m.start_refresh_manifest().unwrap();
    assert!(
        !h.http.requests().is_empty(),
        "Check for updates still works"
    );
    assert_eq!(
        millivolt_tuner::resolve_active_tuner(&h.root).version,
        millivolt_tuner::PINNED_TUNER_VERSION
    );
    assert!(m.overview().staged_app_installer.is_none());
    let msg = assert_outcome(&m, true);
    assert!(
        !msg.starts_with("Updated automatically"),
        "only the check ran: {msg}"
    );
}

#[test]
fn automatic_check_runs_at_most_hourly_and_retries_after_a_failure() {
    let mut h = H::new();
    h.auto_update = Some(true);
    let p = payloads();
    // Nothing published yet: the check fails and does not count as done.
    let m = h.manager();
    assert!(m.check_if_due());
    assert_outcome(&m, false);
    assert!(m.overview().last_checked_unix_s.is_none());

    h.publish(1, &p);
    assert!(
        m.check_if_due(),
        "a failed check is retried on the next event"
    );
    assert_outcome(&m, true);
    assert!(!m.check_if_due(), "a successful check holds for an hour");
}

#[test]
fn auto_update_setting_persists_across_restarts() {
    let mut h = H::new();
    h.auto_update = None;
    let m = h.manager();
    assert!(m.overview().auto_update, "on by default");
    m.set_auto_update(false).unwrap();
    assert!(!m.overview().auto_update);
    assert!(!h.manager().overview().auto_update);
}

// ---------------------------------------------------------------------------
// Remove
// ---------------------------------------------------------------------------

fn pawnio_uninstalled_on_run(h: &H) {
    let probe = h.probe.clone();
    *h.installer.on_run.lock().unwrap() = Some(Box::new(move || {
        *probe.pawnio.lock().unwrap() = None;
    }));
}

#[test]
fn remove_refuses_the_tuner_the_app_and_components_that_are_not_installed() {
    let h = H::new();
    let p = payloads();
    let m = h.refreshed(1, &p);
    for id in [
        ComponentId::SimpleNvidiaUndervolt,
        ComponentId::MillivoltApp,
    ] {
        assert!(m.start_remove(id).is_err(), "{id:?}");
    }
    // Nothing installed on this test machine.
    for id in [
        ComponentId::PawnIoDriver,
        ComponentId::PawnIoModules,
        ComponentId::PresentMonService,
    ] {
        let err = m.start_remove(id).unwrap_err().to_string();
        assert!(err.contains("not installed"), "{id:?}: {err}");
    }
    assert!(h.installer.calls.lock().unwrap().is_empty());
}

#[test]
fn remove_modules_deletes_the_files_and_record_and_keeps_the_driver() {
    let h = H::new();
    let p = payloads();
    *h.probe.pawnio.lock().unwrap() = Some("2.3.0.0".into());
    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PawnIoModules).unwrap();
    assert_outcome(&m, true);
    let dir = h.root.join("pawnio-modules");
    assert!(dir.join("AMDFamily17.bin").is_file());
    let suspended = h.dependants.suspended.load(Ordering::SeqCst);

    m.start_remove(ComponentId::PawnIoModules).unwrap();
    let msg = assert_outcome(&m, true);
    assert!(msg.contains("Removed PawnIO modules 0.2.13"), "{msg}");
    assert!(!dir.join("AMDFamily17.bin").exists());
    assert!(dir.is_dir(), "the storage folder itself stays");
    assert!(!records::modules_record_path(&h.root).exists());
    assert_eq!(
        records::vetted_module_sha256(&h.root, "AMDFamily17.bin"),
        None
    );
    assert_eq!(h.dependants.suspended.load(Ordering::SeqCst), suspended + 1);
    let ov = m.overview();
    let modules = ov.status(ComponentId::PawnIoModules).unwrap();
    assert_eq!(modules.state, ComponentState::NotInstalled);
    assert_eq!(modules.rollback_version, None);
    assert!(
        ov.status(ComponentId::PawnIoDriver)
            .unwrap()
            .installed_version
            .is_some()
    );
    assert!(h.installer.calls.lock().unwrap().is_empty());

    // Installing again works after a removal.
    m.start_install(ComponentId::PawnIoModules).unwrap();
    assert_outcome(&m, true);
    assert!(dir.join("AMDFamily17.bin").is_file());
}

#[test]
fn remove_driver_removes_the_modules_first_then_runs_the_vetted_setup() {
    let h = H::new();
    let p = payloads();
    *h.probe.pawnio.lock().unwrap() = Some("2.3.0.0".into());
    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PawnIoModules).unwrap();
    assert_outcome(&m, true);
    pawnio_uninstalled_on_run(&h);
    let auth_before = h.auth.calls.load(Ordering::SeqCst);

    m.start_remove(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, true);
    assert_eq!(msg, "Removed PawnIO 2.3.0");
    assert!(!h.root.join("pawnio-modules/AMDFamily17.bin").exists());
    let calls = h.installer.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    // The hash-checked vetted setup of the installed version, never a registry path.
    assert!(
        calls[0]
            .0
            .ends_with("downloads/pawnio-driver/2.3.0/PawnIO_setup.exe"),
        "{:?}",
        calls[0].0
    );
    assert_eq!(
        calls[0].1,
        vec!["-uninstall".to_string(), "-silent".to_string()]
    );
    assert!(h.auth.calls.load(Ordering::SeqCst) > auth_before);
    assert!(!m.pending_reboot());
    let ov = m.overview();
    let driver = ov.status(ComponentId::PawnIoDriver).unwrap();
    assert_eq!(driver.state, ComponentState::NotInstalled);
    assert_eq!(driver.rollback_version, None);
}

#[test]
fn remove_driver_uses_a_kept_setup_of_the_installed_version() {
    let h = H::new();
    let p = payloads();
    let kept_dir = h.root.join("downloads/pawnio-driver/2.2.0");
    std::fs::create_dir_all(&kept_dir).unwrap();
    std::fs::write(kept_dir.join("PawnIO_setup.exe"), b"MZ-PawnIO_setup-2.2.0").unwrap();
    std::fs::create_dir_all(records::components_state_dir(&h.root)).unwrap();
    let mut rec = records::InstallersRecord::default();
    rec.pawnio_driver.current = Some(InstallerRef {
        version: "2.2.0".into(),
        file: "PawnIO_setup.exe".into(),
        sha256: sha(b"MZ-PawnIO_setup-2.2.0"),
        authenticode_publisher: Some("namazso.eu".into()),
    });
    records::save_installers_record(&h.root, &rec).unwrap();
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    // The list vets 2.3.0, so only the kept 2.2.0 setup matches what is installed.
    let m = h.refreshed(1, &p);
    pawnio_uninstalled_on_run(&h);

    m.start_remove(ComponentId::PawnIoDriver).unwrap();
    assert_outcome(&m, true);
    let calls = h.installer.calls.lock().unwrap().clone();
    assert!(
        calls[0]
            .0
            .ends_with("downloads/pawnio-driver/2.2.0/PawnIO_setup.exe")
    );
    assert!(
        !h.http.requests().iter().any(|u| u.contains("PawnIO.Setup")),
        "nothing downloaded"
    );
    assert_eq!(
        records::load_installers_record(&h.root).pawnio_driver,
        InstallerPair::default()
    );
}

#[test]
fn remove_driver_without_a_matching_vetted_setup_changes_nothing() {
    let h = H::new();
    let p = payloads();
    *h.probe.pawnio.lock().unwrap() = Some("2.2.0.0".into());
    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PawnIoModules).unwrap();
    assert_outcome(&m, true);

    m.start_remove(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("Installed apps"), "{msg}");
    assert!(h.installer.calls.lock().unwrap().is_empty());
    assert!(
        h.root.join("pawnio-modules/AMDFamily17.bin").is_file(),
        "the modules stay when the driver can't be removed"
    );
}

#[test]
fn remove_driver_flags_a_restart_and_reports_a_setup_that_left_it_installed() {
    let h = H::new();
    let p = payloads();
    *h.probe.pawnio.lock().unwrap() = Some("2.3.0.0".into());
    let m = h.refreshed(1, &p);

    // Exit 3010: removal finishes after a restart (the driver may still be listed until then).
    h.installer.exit_codes.lock().unwrap().push(3010);
    m.start_remove(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, true);
    assert!(msg.contains("restart Windows"), "{msg}");
    assert!(m.pending_reboot());

    // Exit 0 while PawnIO is still installed is a failure, not a success.
    m.start_remove(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("still installed"), "{msg}");

    // Any other exit code is reported.
    h.installer.exit_codes.lock().unwrap().push(5);
    m.start_remove(ComponentId::PawnIoDriver).unwrap();
    let msg = assert_outcome(&m, false);
    assert!(msg.contains("exited with code 5"), "{msg}");
}

#[test]
fn remove_presentmon_uninstalls_by_product_code_and_forgets_the_kept_msi() {
    let h = H::new();
    let p = payloads();
    *h.probe.presentmon.lock().unwrap() = Some(PresentMonInstall {
        version: "2.7.0.0".into(),
        product_code: "{7D3635BD-4731-4157-A8CB-EFB02E029522}".into(),
    });
    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PresentMonService).unwrap();
    assert_outcome(&m, true);
    let probe = h.probe.clone();
    *h.installer.on_run.lock().unwrap() = Some(Box::new(move || {
        *probe.presentmon.lock().unwrap() = None;
    }));

    m.start_remove(ComponentId::PresentMonService).unwrap();
    let msg = assert_outcome(&m, true);
    assert_eq!(msg, "Removed PresentMon 2.7.0");
    let calls = h.installer.calls.lock().unwrap().clone();
    let last = calls.last().unwrap();
    assert_eq!(last.0, PathBuf::from(r"C:\Windows\System32\msiexec.exe"));
    assert_eq!(
        last.1,
        vec![
            "/x".to_string(),
            "{7D3635BD-4731-4157-A8CB-EFB02E029522}".into(),
            "/qn".into(),
            "/norestart".into()
        ]
    );
    let ov = m.overview();
    let pm = ov.status(ComponentId::PresentMonService).unwrap();
    assert_eq!(pm.state, ComponentState::NotInstalled);
    assert_eq!(pm.rollback_version, None);
}

#[test]
fn remove_presentmon_refuses_an_unexpected_product_code() {
    let h = H::new();
    let p = payloads();
    *h.probe.presentmon.lock().unwrap() = Some(PresentMonInstall {
        version: "2.7.0.0".into(),
        product_code: "/i C:\\evil.msi".into(),
    });
    let m = h.refreshed(1, &p);
    m.start_remove(ComponentId::PresentMonService).unwrap();
    assert_outcome(&m, false);
    assert!(h.installer.calls.lock().unwrap().is_empty());
}

#[test]
fn an_unreadable_update_choice_turns_automatic_updates_off() {
    let h = H::new();
    let path = records::settings_path(&h.root);
    let copy = path.with_file_name("settings.json.last-good");
    // A fresh install has no choice yet: on.
    assert!(records::load_settings(&h.root).0.auto_update);
    let off = records::ComponentSettings {
        auto_update: false,
        ..Default::default()
    };
    records::save_settings(&h.root, &off).unwrap();
    std::fs::write(&path, []).unwrap();
    let (settings, recovery) = records::load_settings(&h.root);
    assert_eq!(settings, off);
    assert!(recovery.unwrap().restored);

    std::fs::write(&path, []).unwrap();
    std::fs::write(&copy, [0; 40]).unwrap();
    let (settings, recovery) = records::load_settings(&h.root);
    assert!(!settings.auto_update);
    assert!(!recovery.unwrap().restored);
    // It stays off at the next start.
    let (settings, recovery) = records::load_settings(&h.root);
    assert!(!settings.auto_update);
    assert_eq!(recovery, None);
}

#[test]
fn damaged_component_records_dont_block_installs_or_undo_a_removal() {
    let h = H::new();
    std::fs::create_dir_all(records::components_state_dir(&h.root)).unwrap();
    let installers = records::installers_record_path(&h.root);
    std::fs::write(&installers, b"{").unwrap();
    assert_eq!(
        records::load_installers_record(&h.root),
        records::InstallersRecord::default()
    );
    let record = ModulesRecord {
        schema_version: RECORDS_SCHEMA_VERSION,
        active: ModuleSet {
            version: "0.2.13".into(),
            files: Default::default(),
        },
        previous: None,
    };
    records::save_modules_record(&h.root, &record).unwrap();
    std::fs::write(records::modules_record_path(&h.root), []).unwrap();
    assert_eq!(records::load_modules_record(&h.root), Some(record));
    records::remove_modules_record(&h.root).unwrap();
    assert_eq!(records::load_modules_record(&h.root), None);
}

#[test]
fn damaged_or_missing_active_tuner_reports_unhealthy_and_reset_to_stock_falls_back() {
    use millivolt_shared::{
        GpuSelector, GpuTuner, ReferenceCurveDocument, ServiceError, TunerApplyResult, TunerStatus,
        TuningProfile,
    };
    use millivolt_tuner::verify_sha256_only;

    struct FallbackTuner {
        root: PathBuf,
        last_version: Mutex<Option<String>>,
    }

    impl GpuTuner for FallbackTuner {
        fn status(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError> {
            let bin = millivolt_tuner::resolve_active_tuner(&self.root);
            verify_sha256_only(&bin.exe, &bin.sha256)?;
            *self.last_version.lock().unwrap() = Some(bin.version);
            Ok(TunerStatus::from_document(
                gpu,
                serde_json::from_str("{}").unwrap(),
            ))
        }
        fn apply(&self, _p: &TuningProfile) -> Result<TunerApplyResult, ServiceError> {
            unreachable!()
        }
        fn reset_to_stock(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError> {
            self.status(gpu)
        }
        fn capture_reference_curve(
            &self,
            _gpu: GpuSelector,
        ) -> Result<ReferenceCurveDocument, ServiceError> {
            unreachable!()
        }
        fn cleanup_legacy_logon_task(&self) -> Result<bool, ServiceError> {
            Ok(false)
        }
    }

    let h = H::new();
    let p = payloads();
    h.stage_pinned_tuner();
    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::SimpleNvidiaUndervolt).unwrap();
    assert_outcome(&m, true);

    let active_exe = millivolt_tuner::tuner_exe_path(&h.root, "9.0.11");
    assert!(active_exe.is_file());

    // Overwriting the active binary with zeros must surface Unhealthy (Repair) and fall back.
    std::fs::write(&active_exe, vec![0u8; 64]).unwrap();
    let ov = m.overview();
    let row = ov.status(ComponentId::SimpleNvidiaUndervolt).unwrap();
    assert!(
        matches!(row.state, ComponentState::Unhealthy { .. }),
        "expected Unhealthy for damaged tuner, got {:?}",
        row.state
    );
    assert_eq!(
        millivolt_tuner::resolve_active_tuner(&h.root).version,
        millivolt_tuner::PINNED_TUNER_VERSION
    );

    // Deleting the active binary must still surface Unhealthy and let Reset to Stock succeed
    // via the kept previous/bundled copy.
    std::fs::remove_file(&active_exe).unwrap();
    let ov = m.overview();
    let row = ov.status(ComponentId::SimpleNvidiaUndervolt).unwrap();
    assert!(
        matches!(row.state, ComponentState::Unhealthy { .. }),
        "expected Unhealthy for missing tuner, got {:?}",
        row.state
    );

    let tuner = FallbackTuner {
        root: h.root.clone(),
        last_version: Mutex::new(None),
    };
    let status = crate::engine::reset_and_confirm(&tuner, GpuSelector::Index(0)).unwrap();
    assert!(status.tuning.is_stock());
    assert_eq!(
        tuner.last_version.lock().unwrap().as_deref(),
        Some(millivolt_tuner::PINNED_TUNER_VERSION)
    );

    // Repairing the active version restores healthy UpToDate state and preserves rollback.
    m.start_install(ComponentId::SimpleNvidiaUndervolt).unwrap();
    assert_outcome(&m, true);
    let ov = m.overview();
    let row = ov.status(ComponentId::SimpleNvidiaUndervolt).unwrap();
    assert_eq!(row.state, ComponentState::UpToDate);
    assert_eq!(
        row.rollback_version.as_deref(),
        Some(millivolt_tuner::PINNED_TUNER_VERSION)
    );
}

#[test]
fn damaged_or_missing_pawnio_module_reports_unhealthy() {
    let h = H::new();
    let p = payloads();
    *h.probe.pawnio.lock().unwrap() = Some("2.3.0.0".into());
    let m = h.refreshed(1, &p);
    m.start_install(ComponentId::PawnIoModules).unwrap();
    assert_outcome(&m, true);
    assert_eq!(
        m.overview()
            .status(ComponentId::PawnIoModules)
            .unwrap()
            .state,
        ComponentState::UpToDate
    );

    let mod_file = h.root.join("pawnio-modules").join("AMDFamily17.bin");
    std::fs::write(&mod_file, b"corrupted").unwrap();
    assert!(matches!(
        m.overview()
            .status(ComponentId::PawnIoModules)
            .unwrap()
            .state,
        ComponentState::Unhealthy { .. }
    ));

    std::fs::remove_file(&mod_file).unwrap();
    assert!(matches!(
        m.overview()
            .status(ComponentId::PawnIoModules)
            .unwrap()
            .state,
        ComponentState::Unhealthy { .. }
    ));
}

#[test]
fn copy_atomic_flushes_replaces_and_cleans_up_temp_file_on_error() {
    let h = H::new();
    let src = h.root.join("src.bin");
    let dest = h.root.join("dest.bin");
    std::fs::write(&src, b"hello-world").unwrap();
    copy_atomic(&src, &dest).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello-world");
    assert!(!dest.with_extension("tmp-copy").exists());

    let missing = h.root.join("does-not-exist.bin");
    assert!(copy_atomic(&missing, &dest).is_err());
    assert!(!dest.with_extension("tmp-copy").exists());
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello-world");
}
