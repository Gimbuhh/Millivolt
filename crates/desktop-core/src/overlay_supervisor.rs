//! Supervisor for `millivolt-overlay.exe` over inherited anonymous pipes.
//!
//! Never exposes a named pipe; uses `KillOnCloseJob` so the overlay exits cleanly if the desktop
//! backend crashes, and applies bounded backoff if the overlay itself exits unexpectedly.

use std::io::BufWriter;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use millivolt_shared::{
    FrameBatch, OVERLAY_PROTOCOL_VERSION, OverlayCommand, OverlayEvent, OverlayLayout,
    TelemetrySnapshot, read_frame, write_frame,
};
use millivolt_win32::job::KillOnCloseJob;
use tracing::{info, warn};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_SAMPLES_PER_IPC_FRAME: usize = 256;

// Own the child from spawn onward, even if job assignment or the handshake fails.
struct OverlayChild(Child);

impl Drop for OverlayChild {
    fn drop(&mut self) {
        if self.0.kill().is_ok() {
            millivolt_win32::process::wait_for_exit(&self.0, Duration::from_secs(1));
        }
    }
}

struct RunningOverlay {
    child: OverlayChild,
    stdin: BufWriter<ChildStdin>,
    events_rx: Receiver<OverlayEvent>,
    _job: Option<KillOnCloseJob>,
}

impl RunningOverlay {
    fn spawn(exe: &PathBuf) -> Result<Self> {
        let job = KillOnCloseJob::new().ok();
        let child = Command::new(exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .with_context(|| format!("failed spawning {}", exe.display()))?;

        let mut owned = OverlayChild(child);
        let child = &mut owned.0;
        if let Some(ref j) = job {
            let _ = j.assign_child(child);
        }

        let stdin_raw = child
            .stdin
            .take()
            .context("overlay child stdin handle missing")?;
        let mut stdout_raw = child
            .stdout
            .take()
            .context("overlay child stdout handle missing")?;
        let mut stdin = BufWriter::new(stdin_raw);

        write_frame(
            &mut stdin,
            &OverlayCommand::Hello {
                protocol_version: OVERLAY_PROTOCOL_VERSION,
            },
        )
        .context("failed sending OverlayCommand::Hello")?;

        let (tx, rx) = mpsc::channel::<OverlayEvent>();
        thread::Builder::new()
            .name("millivolt-overlay-stdout".into())
            .spawn(move || {
                while let Ok(ev) = read_frame::<_, OverlayEvent>(&mut stdout_raw) {
                    let done = matches!(ev, OverlayEvent::Exited { .. });
                    if tx.send(ev).is_err() || done {
                        break;
                    }
                }
            })
            .context("failed spawning overlay stdout reader")?;

        Self::wait_for_hello(&rx, Duration::from_secs(5))?;
        Ok(Self {
            child: owned,
            stdin,
            events_rx: rx,
            _job: job,
        })
    }

    fn wait_for_hello(rx: &Receiver<OverlayEvent>, timeout: Duration) -> Result<()> {
        let ack = rx
            .recv_timeout(timeout)
            .context("waiting for overlay HelloAck")?;
        match ack {
            OverlayEvent::HelloAck {
                protocol_version,
                overlay_version,
            } => {
                if protocol_version != OVERLAY_PROTOCOL_VERSION {
                    bail!(
                        "overlay protocol mismatch: hub v{OVERLAY_PROTOCOL_VERSION}, overlay v{protocol_version}"
                    );
                }
                info!(
                    version = %overlay_version,
                    protocol = protocol_version,
                    "millivolt-overlay connected over anonymous pipes"
                );
            }
            OverlayEvent::Error { code, message } => {
                bail!("overlay rejected handshake ({code:?}): {message}");
            }
            other => bail!("unexpected overlay handshake reply: {other:?}"),
        }

        Ok(())
    }

    fn send(&mut self, cmd: &OverlayCommand) -> Result<()> {
        write_frame(&mut self.stdin, cmd).context("failed writing to overlay stdin")
    }

    /// `history`: the batch replaces the frames the overlay has.
    fn send_frame_batch(&mut self, batch: &FrameBatch, history: bool) -> Result<()> {
        for (i, chunk) in batch.samples.chunks(MAX_SAMPLES_PER_IPC_FRAME).enumerate() {
            self.send(&OverlayCommand::FrameBatch {
                batch: FrameBatch {
                    pid: batch.pid,
                    samples: chunk.to_vec(),
                },
                history: history && i == 0,
            })?;
        }
        Ok(())
    }

    fn shutdown(mut self) {
        let _ = self.send(&OverlayCommand::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            match self.events_rx.recv_timeout(Duration::from_millis(40)) {
                Ok(OverlayEvent::Exited { .. }) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break;
                }
                _ => {}
            }
        }
    }
}

/// Manages lifecycle and message forwarding for `millivolt-overlay.exe`.
pub struct OverlaySupervisor {
    exe_path: Option<PathBuf>,
    proc: Option<RunningOverlay>,
    last_error: Option<String>,
    restart_after: Option<Instant>,
    backoff_secs: u64,
    disabled: bool,
    /// The game window the overlay belongs to, for an overlay that starts later.
    game_window: Option<i64>,
    /// Overlay processes started so far.
    starts: u64,
}

impl OverlaySupervisor {
    pub fn new(disabled: bool) -> Self {
        let exe_path = if disabled {
            None
        } else {
            resolve_overlay_exe()
        };
        let last_error = if !disabled && exe_path.is_none() {
            Some("millivolt-overlay.exe not found next to desktop binary; build workspace binaries to enable the native HUD".into())
        } else {
            None
        };
        Self {
            exe_path,
            proc: None,
            last_error,
            restart_after: None,
            backoff_secs: 1,
            disabled,
            game_window: None,
            starts: 0,
        }
    }

    /// The number of the overlay process that is running. A new one has no frames yet.
    pub fn running_start(&self) -> Option<u64> {
        self.proc.is_some().then_some(self.starts)
    }

    pub fn is_running(&self) -> bool {
        self.proc.is_some()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Ensure the overlay child is spawned when visible (or keep retrying with bounded backoff).
    pub fn ensure_started(&mut self, layout: &OverlayLayout, visible: bool) {
        if self.disabled || self.proc.is_some() {
            return;
        }
        if let Some(when) = self.restart_after
            && Instant::now() < when
        {
            return;
        }
        let Some(ref exe) = self.exe_path else {
            self.exe_path = resolve_overlay_exe();
            return;
        };

        match RunningOverlay::spawn(exe) {
            Ok(mut proc) => {
                if let Err(err) = proc
                    .send(&OverlayCommand::Layout {
                        layout: Box::new(layout.clone()),
                    })
                    .and_then(|()| {
                        proc.send(&OverlayCommand::Stacking {
                            game_window: self.game_window,
                        })
                    })
                    .and_then(|()| proc.send(&OverlayCommand::Visibility { visible }))
                {
                    warn!(error = %err, "failed sending initial layout/visibility to overlay");
                    proc.shutdown();
                    self.schedule_restart(err.to_string());
                    return;
                }
                self.proc = Some(proc);
                self.starts += 1;
                self.last_error = None;
                self.backoff_secs = 1;
                self.restart_after = None;
            }
            Err(err) => {
                warn!(error = %err, "failed to launch millivolt-overlay.exe");
                self.schedule_restart(err.to_string());
            }
        }
    }

    pub fn poll_events(&mut self) {
        let mut exited = false;
        if let Some(ref mut proc) = self.proc {
            while let Ok(ev) = proc.events_rx.try_recv() {
                match ev {
                    OverlayEvent::Ready { .. } => {
                        self.last_error = None;
                    }
                    OverlayEvent::Error { code, message } => {
                        warn!(?code, %message, "overlay reported error");
                        self.last_error = Some(format!("{code:?}: {message}"));
                    }
                    OverlayEvent::Exited { .. } => {
                        exited = true;
                        break;
                    }
                    _ => {}
                }
            }
            if !exited && let Ok(Some(status)) = proc.child.0.try_wait() {
                warn!(?status, "millivolt-overlay.exe exited unexpectedly");
                exited = true;
            }
        }
        if exited {
            self.proc = None;
            self.schedule_restart("overlay process exited unexpectedly; restarting".into());
        }
    }

    pub fn send_layout(&mut self, layout: &OverlayLayout) {
        if let Some(ref mut proc) = self.proc
            && let Err(err) = proc.send(&OverlayCommand::Layout {
                layout: Box::new(layout.clone()),
            })
        {
            warn!(error = %err, "failed sending layout to overlay");
            self.drop_broken(err.to_string());
        }
    }

    pub fn send_visibility(&mut self, visible: bool) {
        if let Some(ref mut proc) = self.proc
            && let Err(err) = proc.send(&OverlayCommand::Visibility { visible })
        {
            warn!(error = %err, "failed sending visibility to overlay");
            self.drop_broken(err.to_string());
        }
    }

    /// The game window the overlay belongs to, or `None` to stay above every window.
    pub fn set_game_window(&mut self, game_window: Option<isize>) {
        let game_window = game_window.map(|w| w as i64);
        if self.game_window == game_window {
            return;
        }
        self.game_window = game_window;
        if let Some(ref mut proc) = self.proc
            && let Err(err) = proc.send(&OverlayCommand::Stacking { game_window })
        {
            warn!(error = %err, "failed sending the game window to overlay");
            self.drop_broken(err.to_string());
        }
    }

    pub fn send_snapshot(&mut self, snapshot: &TelemetrySnapshot) {
        if let Some(ref mut proc) = self.proc
            && let Err(err) = proc.send(&OverlayCommand::Snapshot {
                snapshot: Box::new(snapshot.clone()),
            })
        {
            warn!(error = %err, "failed sending snapshot to overlay");
            self.drop_broken(err.to_string());
        }
    }

    pub fn send_frame_batch(&mut self, batch: &FrameBatch) {
        self.send_frames(batch, false);
    }

    /// Replace the frames the overlay has with `batch`.
    pub fn send_frame_history(&mut self, batch: &FrameBatch) {
        self.send_frames(batch, true);
    }

    fn send_frames(&mut self, batch: &FrameBatch, history: bool) {
        if let Some(ref mut proc) = self.proc
            && let Err(err) = proc.send_frame_batch(batch, history)
        {
            warn!(error = %err, "failed sending frame batch to overlay");
            self.drop_broken(err.to_string());
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(proc) = self.proc.take() {
            proc.shutdown();
        }
    }

    fn drop_broken(&mut self, reason: String) {
        if let Some(proc) = self.proc.take() {
            proc.shutdown();
        }
        self.schedule_restart(reason);
    }

    fn schedule_restart(&mut self, reason: String) {
        self.last_error = Some(reason);
        self.restart_after = Some(Instant::now() + Duration::from_secs(self.backoff_secs));
        self.backoff_secs = (self.backoff_secs * 2).min(15);
    }
}

impl Drop for OverlaySupervisor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Locate `millivolt-overlay.exe` next to the desktop binary or in sibling Cargo target dirs.
fn resolve_overlay_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let sibling = dir.join("millivolt-overlay.exe");
    if sibling.is_file() {
        return Some(sibling);
    }
    // Dev fallback: `target/debug/millivolt-overlay.exe` or `target/release/millivolt-overlay.exe`
    for ancestor in dir.ancestors().take(4) {
        for profile in ["release", "debug"] {
            let candidate = ancestor
                .join("target")
                .join(profile)
                .join("millivolt-overlay.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_handshake_rejects_silence_and_disconnect() {
        let (tx, rx) = mpsc::channel();
        let err = RunningOverlay::wait_for_hello(&rx, Duration::from_millis(10)).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&mpsc::RecvTimeoutError::Timeout));
        drop(tx);
        let err = RunningOverlay::wait_for_hello(&rx, Duration::from_secs(1)).unwrap_err();
        assert_eq!(
            err.downcast_ref(),
            Some(&mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
