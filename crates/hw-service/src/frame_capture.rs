//! Frame capture for a game on a virtual display (`ServiceRequest::ReadGameFrames`).
//!
//! The PresentMon Service follows every frame to the screen and never completes one on an
//! indirect display. PresentMon's own console program can leave the display out, so the service
//! runs it for the one game that needs it and reads its CSV rows. The program is part of the
//! vetted PresentMon package. Its SHA-256 is pinned here and checked before every start, on a
//! copy in protected storage, so the installed file is never held open.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use millivolt_shared::{
    FrameCaptureState, FrameSample, GameFrames, GraphicsApi, MAX_GAME_FRAMES, StorageHealth,
};
use millivolt_win32::acl::{apply_protected_dacl, create_protected_dir_all, verify_storage_paths};
use millivolt_win32::etw::{flush_trace_session, stop_trace_session};
use millivolt_win32::job::KillOnCloseJob;
use millivolt_win32::process::wait_for_exit;
use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};

/// PresentMon version whose console program is pinned. Must match `components-manifest.json`.
pub const CONSOLE_VERSION: &str = "2.6.1";
const CONSOLE_EXE: &str = "PresentMon-2.6.1-x64.exe";
/// SHA-256 of [`CONSOLE_EXE`]: the same in the vetted MSI, on the reference PC and in Intel's
/// release (see hardware-notes).
const CONSOLE_SHA256: &str = "809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a";
const CONSOLE_SIZE: u64 = 980_320;

/// Trace session of the console program, apart from the PresentMon Service's own.
const SESSION_NAME: &str = "MillivoltFrames";

/// How often Windows is asked to hand over buffered frames. The console program never asks, so
/// frames would arrive once a second. At 30 ms they were 130 ms old (see hardware-records).
const FLUSH_PERIOD: Duration = Duration::from_millis(30);

/// Rows kept for the readers: over 4 s at 500 FPS.
const MAX_ROWS: usize = 2_048;

/// The game's swapchain is the one with the most frames in this much time.
const SWAPCHAIN_WINDOW_MS: f64 = 1_000.0;

const STOP_WAIT: Duration = Duration::from_secs(2);
/// How long a program that closed its output gets to exit before its exit code is given up.
const EXIT_WAIT: Duration = Duration::from_millis(500);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts the program that lists a process's frames.
pub trait FrameTool: Send + Sync + 'static {
    fn start(&self, pid: u32) -> Result<Box<dyn RunningFrameTool>, String>;
}

/// One run of a [`FrameTool`].
pub trait RunningFrameTool: Send {
    /// The CSV output. Taken once.
    fn output(&mut self) -> Option<Box<dyn Read + Send>>;
    /// Ask for the frames buffered so far.
    fn flush(&self);
    /// The exit code of a program that ended by itself, for the log.
    fn exit_code(&mut self) -> Option<i32>;
    /// End the program and everything it left running.
    fn stop(&mut self);
}

// ---------------------------------------------------------------------------
// PresentMon's console program
// ---------------------------------------------------------------------------

/// The pinned console program of the installed PresentMon package.
pub struct PresentMonConsole {
    storage_root: PathBuf,
    installed: PathBuf,
}

impl PresentMonConsole {
    pub fn new(storage_root: PathBuf) -> Self {
        let program_files = std::env::var_os("ProgramFiles")
            .map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
        Self {
            storage_root,
            installed: program_files
                .join(r"Intel\PresentMon\PresentMonConsoleApplication")
                .join(CONSOLE_EXE),
        }
    }

    /// Copy the installed program to protected storage (unless that copy is already right) and
    /// return the verified copy.
    fn stage(&self) -> Result<PathBuf, String> {
        let folder = self.storage_root.join("presentmon");
        let bytes = match read_verified(&self.installed) {
            Ok(bytes) => bytes,
            Err(e) => {
                // Nothing stays behind once PresentMon is removed.
                if !self.installed.exists() && folder.exists() {
                    let _ = std::fs::remove_dir_all(&folder);
                }
                return Err(e);
            }
        };
        let dest = folder.join(CONSOLE_VERSION).join(CONSOLE_EXE);
        if read_verified(&dest).is_err() {
            let dir = folder.join(CONSOLE_VERSION);
            create_protected_dir_all(&self.storage_root, &dir).map_err(|e| e.to_string())?;
            let tmp = dest.with_extension("tmp-copy");
            std::fs::write(&tmp, &bytes)
                .and_then(|()| std::fs::rename(&tmp, &dest))
                .map_err(|e| format!("cannot copy '{}': {e}", dest.display()))?;
            apply_protected_dacl(&dest).map_err(|e| e.to_string())?;
        }
        if let StorageHealth::Insecure { reason } =
            verify_storage_paths(&self.storage_root, &[&dest])
        {
            return Err(reason);
        }
        read_verified(&dest)?;
        Ok(dest)
    }
}

/// The file's content, if it is exactly the pinned program.
fn read_verified(path: &Path) -> Result<Vec<u8>, String> {
    let describe = |e: std::io::Error| format!("cannot read '{}': {e}", path.display());
    let size = std::fs::metadata(path).map_err(describe)?.len();
    if size != CONSOLE_SIZE {
        return Err(format!("'{}' has an unexpected size", path.display()));
    }
    let bytes = std::fs::read(path).map_err(describe)?;
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if hash != CONSOLE_SHA256 {
        return Err(format!("SHA-256 mismatch for '{}'", path.display()));
    }
    Ok(bytes)
}

fn console_args(pid: u32) -> Vec<String> {
    let pid = pid.to_string();
    [
        "--process_id",
        &pid,
        "--session_name",
        SESSION_NAME,
        "--stop_existing_session",
        "--terminate_on_proc_exit",
        // Display tracking can only be left out together with GPU tracking.
        "--no_track_display",
        "--no_track_gpu",
        "--no_track_input",
        "--no_console_stats",
        "--output_stdout",
        "--qpc_time_ms",
    ]
    .map(String::from)
    .to_vec()
}

impl FrameTool for PresentMonConsole {
    fn start(&self, pid: u32) -> Result<Box<dyn RunningFrameTool>, String> {
        let exe = self.stage()?;
        let job = KillOnCloseJob::new().map_err(|e| e.to_string())?;
        let mut child = Command::new(&exe)
            .args(console_args(pid))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("cannot start '{}': {e}", exe.display()))?;
        if let Err(e) = job.assign_child(&child) {
            let _ = child.kill();
            return Err(e.to_string());
        }
        if let Some(stderr) = child.stderr.take() {
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    warn!(line, "PresentMon console program");
                }
            });
        }
        Ok(Box::new(RunningConsole { child, _job: job }))
    }
}

struct RunningConsole {
    child: Child,
    /// Ends the program if the service dies.
    _job: KillOnCloseJob,
}

impl RunningFrameTool for RunningConsole {
    fn output(&mut self) -> Option<Box<dyn Read + Send>> {
        self.child.stdout.take().map(|out| Box::new(out) as _)
    }

    fn flush(&self) {
        // The session is missing while the program starts and once it has ended.
        if let Err(e) = flush_trace_session(SESSION_NAME) {
            debug!(error = %e, "could not flush the frame capture session");
        }
    }

    fn exit_code(&mut self) -> Option<i32> {
        if !wait_for_exit(&self.child, EXIT_WAIT) {
            return None;
        }
        self.child.try_wait().ok().flatten()?.code()
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        if wait_for_exit(&self.child, STOP_WAIT) {
            let _ = self.child.wait();
        }
        stop_leftover_session();
    }
}

/// A console program that was killed leaves its trace session running in Windows.
pub fn stop_leftover_session() {
    match stop_trace_session(SESSION_NAME) {
        Ok(true) => debug!("stopped the frame capture session"),
        Ok(false) => {}
        Err(e) => warn!(error = %e, "could not stop the frame capture session"),
    }
}

// ---------------------------------------------------------------------------
// CSV rows
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    swapchain: u64,
    api: GraphicsApi,
    sample: FrameSample,
}

/// Where the needed columns are. Counted from the end of a row, because the program writes the
/// process name in the first column as it is, and a file name may contain commas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Columns {
    count: usize,
    swapchain: usize,
    runtime: usize,
    start: usize,
    busy: usize,
    between_presents: usize,
}

impl Columns {
    fn from_header(line: &str) -> Option<Self> {
        let names: Vec<&str> = line.trim_start_matches('\u{feff}').split(',').collect();
        let from_end = |name: &str| Some(names.len() - names.iter().position(|n| *n == name)?);
        Some(Self {
            count: names.len(),
            swapchain: from_end("SwapChainAddress")?,
            runtime: from_end("PresentRuntime")?,
            start: from_end("CPUStartQPCTimeInMs")?,
            busy: from_end("MsCPUBusy")?,
            between_presents: from_end("MsBetweenPresents")?,
        })
    }

    fn row(&self, line: &str) -> Option<Row> {
        let fields: Vec<&str> = line.split(',').collect();
        if fields.len() < self.count {
            return None;
        }
        let field = |from_end: usize| fields[fields.len() - from_end];
        let start_ms: f64 = field(self.start).parse().ok()?;
        let busy_ms: f64 = field(self.busy).parse().ok()?;
        let frametime_ms: f32 = field(self.between_presents).parse().ok()?;
        if !start_ms.is_finite()
            || !busy_ms.is_finite()
            || !(frametime_ms > 0.0 && frametime_ms < 10_000.0)
        {
            return None;
        }
        Some(Row {
            swapchain: u64::from_str_radix(field(self.swapchain).strip_prefix("0x")?, 16).ok()?,
            api: match field(self.runtime) {
                "DXGI" => GraphicsApi::Dxgi,
                "D3D9" => GraphicsApi::D3d9,
                _ => GraphicsApi::Unknown,
            },
            // The tool gives the start of the frame's work, which ends with its present.
            sample: FrameSample {
                t_ms: start_ms + busy_ms,
                frametime_ms,
            },
        })
    }
}

#[derive(Default)]
struct Rows {
    ended: bool,
    rows: VecDeque<Row>,
    /// Rows received so far; the newest in `rows` is number `received - 1`.
    received: u64,
}

impl Rows {
    fn push(&mut self, row: Row) {
        if self.rows.len() == MAX_ROWS {
            self.rows.pop_front();
        }
        self.rows.push_back(row);
        self.received += 1;
    }

    /// The swapchain with the most frames in the last second: the game's, not a launcher's or
    /// an in-game browser's.
    fn main_swapchain(&self) -> Option<u64> {
        let newest = self.rows.back()?.sample.t_ms;
        let mut counts: HashMap<u64, usize> = HashMap::new();
        for row in self.rows.iter().rev() {
            if newest - row.sample.t_ms <= SWAPCHAIN_WINDOW_MS {
                *counts.entry(row.swapchain).or_default() += 1;
            }
        }
        counts
            .into_iter()
            .max_by_key(|&(s, n)| (n, s))
            .map(|(s, _)| s)
    }

    /// The main swapchain's frames from number `cursor` on, and the cursor for the next read.
    fn read(&self, cursor: u64) -> (GameFrames, u64) {
        let state = if self.ended {
            FrameCaptureState::Unavailable
        } else if self.received == 0 {
            FrameCaptureState::Starting
        } else {
            FrameCaptureState::Running
        };
        let mut out = GameFrames {
            state,
            ..Default::default()
        };
        let main = self.main_swapchain();
        let first = self.received - self.rows.len() as u64;
        let mut next = cursor.max(first);
        for row in self.rows.iter().skip((next - first) as usize) {
            if out.samples.len() == MAX_GAME_FRAMES {
                break;
            }
            if Some(row.swapchain) == main {
                out.graphics_api = row.api;
                out.samples.push(row.sample);
            }
            next += 1;
        }
        (out, next)
    }
}

// ---------------------------------------------------------------------------
// Captures
// ---------------------------------------------------------------------------

/// A capture runs as long as something holds it.
struct Capture {
    pid: u32,
    rows: Arc<Mutex<Rows>>,
    stop: Sender<()>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

/// One client's view of a capture. Dropping the last one ends the capture.
pub struct FrameReader {
    capture: Arc<Capture>,
    cursor: u64,
}

impl FrameReader {
    pub fn pid(&self) -> u32 {
        self.capture.pid
    }

    /// Frames since the last call.
    pub fn read(&mut self) -> GameFrames {
        let (frames, next) = lock(&self.capture.rows).read(self.cursor);
        self.cursor = next;
        frames
    }
}

/// Runs at most one capture. Clients that ask for the same game share it.
pub struct FrameCaptures {
    tool: Arc<dyn FrameTool>,
    current: Mutex<Option<Weak<Capture>>>,
    /// Held by a capture's thread until its program and trace session are gone, so the next one
    /// never meets the last one's session.
    running: Arc<Mutex<()>>,
}

impl FrameCaptures {
    pub fn new(tool: Arc<dyn FrameTool>) -> Self {
        Self {
            tool,
            current: Mutex::new(None),
            running: Arc::new(Mutex::new(())),
        }
    }

    /// A reader for `pid`'s frames, starting the capture if needed. `None` while another game is
    /// captured for another client.
    pub fn open(&self, pid: u32) -> Option<FrameReader> {
        // To the console program, process 0 means every process.
        if pid == 0 {
            return None;
        }
        let mut current = lock(&self.current);
        if let Some(capture) = current.as_ref().and_then(Weak::upgrade)
            && !lock(&capture.rows).ended
        {
            return (capture.pid == pid).then(|| {
                let cursor = lock(&capture.rows).received;
                FrameReader { capture, cursor }
            });
        }
        let (stop, stopped) = channel();
        let rows = Arc::new(Mutex::new(Rows::default()));
        let (tool, running) = (Arc::clone(&self.tool), Arc::clone(&self.running));
        let thread_rows = Arc::clone(&rows);
        std::thread::spawn(move || {
            let _running = lock(&running);
            run_capture(&*tool, pid, &thread_rows, &stopped);
            lock(&thread_rows).ended = true;
        });
        let capture = Arc::new(Capture { pid, rows, stop });
        *current = Some(Arc::downgrade(&capture));
        Some(FrameReader { capture, cursor: 0 })
    }

    /// End the capture and wait until its program is gone (service stop).
    pub fn shutdown(&self) {
        if let Some(capture) = lock(&self.current).as_ref().and_then(Weak::upgrade) {
            let _ = capture.stop.send(());
        }
        drop(lock(&self.running));
    }
}

/// Runs the tool for `pid` until `stopped` fires or the tool ends by itself.
fn run_capture(tool: &dyn FrameTool, pid: u32, rows: &Arc<Mutex<Rows>>, stopped: &Receiver<()>) {
    // The client may have gone while the previous capture ended.
    if !matches!(
        stopped.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ) {
        return;
    }
    let mut run = match tool.start(pid) {
        Ok(run) => run,
        Err(e) => {
            warn!(pid, error = %e, "no frame capture for the game on a virtual display");
            return;
        }
    };
    info!(
        pid,
        "started the frame capture for a game on a virtual display"
    );
    let started = Instant::now();
    let mut ended_by_itself = false;
    if let Some(output) = run.output() {
        let thread_rows = Arc::clone(rows);
        std::thread::spawn(move || {
            read_rows(output, &thread_rows);
            lock(&thread_rows).ended = true;
        });
        // A timer only while such a game runs: Windows has no event for "frames are buffered".
        while matches!(
            stopped.recv_timeout(FLUSH_PERIOD),
            Err(RecvTimeoutError::Timeout)
        ) {
            if lock(rows).ended {
                ended_by_itself = true;
                break;
            }
            run.flush();
        }
    }
    let exit_code = if ended_by_itself {
        run.exit_code()
    } else {
        None
    };
    run.stop();
    let frames = lock(rows).received;
    let ran_s = started.elapsed().as_secs();
    if ended_by_itself {
        info!(
            pid,
            ran_s,
            frames,
            ?exit_code,
            "ended the frame capture: its program ended by itself"
        );
    } else {
        info!(
            pid,
            ran_s, frames, "ended the frame capture: no one reads it any more"
        );
    }
}

fn read_rows(output: Box<dyn Read + Send>, rows: &Mutex<Rows>) {
    let mut lines = BufReader::new(output).split(b'\n').map_while(Result::ok);
    let text = |line: Vec<u8>| String::from_utf8_lossy(&line).trim_end().to_string();
    let Some(header) = lines.next().map(text) else {
        return;
    };
    let Some(columns) = Columns::from_header(&header) else {
        warn!(
            header,
            "unexpected output from PresentMon's console program"
        );
        return;
    };
    for line in lines {
        if let Some(row) = columns.row(&text(line)) {
            lock(rows).push(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Header and first row of a real run (hardware-records, "Games on Parsec's virtual display").
    const HEADER: &str = "Application,ProcessID,SwapChainAddress,PresentRuntime,SyncInterval,PresentFlags,TimeInSeconds,MsBetweenSimulationStart,MsBetweenPresents,MsInPresentAPI,MsRenderPresentLatency,CPUStartQPCTimeInMs,MsBetweenAppStart,MsCPUBusy,MsCPUWait";
    const ROW: &str = "powershell.exe,27676,0x1E266FDAFF0,DXGI,1,0,59.9841,NA,16.53310000000000,16.96730000000000,0.00000000000000,39641616.9042,17.0087,0.0414,16.9673";

    fn row_text(chain: u64, t_ms: f64, ms: f64) -> String {
        format!("a.exe,7,{chain:#X},DXGI,1,0,1.0,NA,{ms},0.1,0,{t_ms},{ms},0.1,0.1\r\n")
            .replace("0X", "0x")
    }

    #[test]
    fn a_real_row_is_read_whatever_the_process_is_called() {
        let columns = Columns::from_header(&format!("\u{feff}{HEADER}")).unwrap();
        let row = columns.row(ROW).unwrap();
        assert_eq!(row.swapchain, 0x1E2_66FD_AFF0);
        assert_eq!(row.api, GraphicsApi::Dxgi);
        // Its start plus the CPU's work on it.
        assert!((row.sample.t_ms - 39_641_616.945_6).abs() < 0.001);
        assert_eq!(row.sample.frametime_ms, 16.5331);
        assert_eq!(columns.row(&format!("a,b,{ROW}")), Some(row));
    }

    #[test]
    fn damaged_rows_and_unknown_headers_give_no_frames() {
        let columns = Columns::from_header(HEADER).unwrap();
        for bad in ["", "a.exe,7", &ROW.replace("16.53310000000000", "NA")] {
            assert_eq!(columns.row(bad), None, "{bad}");
        }
        assert_eq!(columns.row(&ROW.replace("16.53310000000000", "0")), None);
        assert_eq!(columns.row(&ROW.replace("16.53310000000000", "inf")), None);
        assert!(Columns::from_header("Application,ProcessID").is_none());
    }

    #[test]
    fn reads_return_each_main_frame_once_and_never_too_many() {
        let columns = Columns::from_header(HEADER).unwrap();
        let mut rows = Rows::default();
        for i in 0..700_u32 {
            let t = f64::from(i) * 5.0;
            rows.push(columns.row(row_text(1, t, 5.0).trim_end()).unwrap());
            if i % 10 == 0 {
                rows.push(columns.row(row_text(2, t, 50.0).trim_end()).unwrap());
            }
        }
        let (first, cursor) = rows.read(0);
        assert_eq!(first.samples.len(), MAX_GAME_FRAMES);
        let (second, cursor) = rows.read(cursor);
        assert_eq!(first.samples.len() + second.samples.len(), 700);
        assert!(second.samples.iter().all(|s| s.frametime_ms == 5.0));
        assert!(rows.read(cursor).0.samples.is_empty());

        // A reader that fell behind continues with the oldest row still kept.
        for i in 700..4_000_u32 {
            let text = row_text(1, f64::from(i) * 5.0, 5.0);
            rows.push(columns.row(text.trim_end()).unwrap());
        }
        assert_eq!(rows.rows.len(), MAX_ROWS);
        assert_eq!(
            rows.read(cursor).0.samples[0].t_ms,
            (4_000 - 2_048) as f64 * 5.0 + 0.1
        );
    }

    /// A tool whose output comes from the test. Its output ends when it is stopped.
    #[derive(Default)]
    struct FakeTool {
        started: Mutex<Vec<u32>>,
        alive: Arc<AtomicUsize>,
        overlapped: Arc<AtomicUsize>,
        flushes: Arc<AtomicUsize>,
        fail: bool,
        ends_by_itself: bool,
    }

    struct FakeRun {
        output: Option<std::io::PipeReader>,
        writer: Option<std::io::PipeWriter>,
        alive: Arc<AtomicUsize>,
        flushes: Arc<AtomicUsize>,
    }

    impl FrameTool for FakeTool {
        fn start(&self, pid: u32) -> Result<Box<dyn RunningFrameTool>, String> {
            use std::io::Write;
            lock(&self.started).push(pid);
            if self.fail {
                return Err("not installed".into());
            }
            if self.alive.fetch_add(1, Ordering::SeqCst) > 0 {
                self.overlapped.fetch_add(1, Ordering::SeqCst);
            }
            let (reader, mut writer) = std::io::pipe().unwrap();
            write!(writer, "{HEADER}\r\n{}", row_text(1, 10.0, 8.0)).unwrap();
            Ok(Box::new(FakeRun {
                output: Some(reader),
                writer: (!self.ends_by_itself).then_some(writer),
                alive: Arc::clone(&self.alive),
                flushes: Arc::clone(&self.flushes),
            }))
        }
    }

    impl RunningFrameTool for FakeRun {
        fn output(&mut self) -> Option<Box<dyn Read + Send>> {
            self.output.take().map(|o| Box::new(o) as _)
        }
        fn flush(&self) {
            self.flushes.fetch_add(1, Ordering::SeqCst);
        }
        fn exit_code(&mut self) -> Option<i32> {
            Some(0)
        }
        fn stop(&mut self) {
            self.writer = None;
            self.alive.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn clients_of_one_game_share_a_capture_that_ends_with_the_last_of_them() {
        let tool = Arc::new(FakeTool::default());
        let captures = FrameCaptures::new(tool.clone());
        assert!(captures.open(0).is_none(), "0 would capture every process");
        let mut first = captures.open(7).unwrap();
        eventually("a frame arrives", || first.read().samples.len() == 1);
        let second = captures.open(7).unwrap();
        assert!(captures.open(8).is_none(), "one game at a time");
        eventually("flushed", || tool.flushes.load(Ordering::SeqCst) > 0);
        drop(first);
        assert_eq!(tool.alive.load(Ordering::SeqCst), 1);
        drop(second);
        // The next game starts only once the last program is gone.
        let mut next = captures.open(8).unwrap();
        eventually("a frame arrives", || next.read().samples.len() == 1);
        assert_eq!(*lock(&tool.started), [7, 8]);
        assert_eq!(tool.overlapped.load(Ordering::SeqCst), 0);
        captures.shutdown();
        assert_eq!(tool.alive.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_tool_that_fails_or_ends_says_unavailable_and_can_be_started_again() {
        for (fail, ends_by_itself) in [(true, false), (false, true)] {
            let tool = Arc::new(FakeTool {
                fail,
                ends_by_itself,
                ..Default::default()
            });
            let captures = FrameCaptures::new(tool.clone());
            let mut reader = captures.open(7).unwrap();
            eventually("unavailable", || {
                reader.read().state == FrameCaptureState::Unavailable
            });
            let _again = captures.open(7).unwrap();
            eventually("started again", || lock(&tool.started).len() == 2);
        }
    }

    #[test]
    fn the_pin_matches_the_vetted_presentmon() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../components-manifest.json");
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let vetted = manifest["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "present_mon_service")
            .unwrap();
        // After a PresentMon update, pin its console program too (DEVELOPMENT.md).
        assert_eq!(vetted["version"], CONSOLE_VERSION);
        assert!(CONSOLE_EXE.contains(CONSOLE_VERSION));
    }

    #[test]
    fn only_the_pinned_program_is_accepted() {
        let dir = std::env::temp_dir().join(format!("mv_frames_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(CONSOLE_EXE);
        assert!(read_verified(&exe).is_err(), "missing");
        std::fs::write(&exe, b"MZ").unwrap();
        assert!(read_verified(&exe).unwrap_err().contains("size"));
        std::fs::write(&exe, vec![0; CONSOLE_SIZE as usize]).unwrap();
        assert!(read_verified(&exe).unwrap_err().contains("SHA-256"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "live: needs PresentMon 2.6.1 installed"]
    fn the_installed_program_is_the_pinned_one() {
        let console = PresentMonConsole::new(PathBuf::from("unused"));
        read_verified(&console.installed).unwrap();
    }
}
