//! Foreground-game watcher with non-game exclusions, manual PID override, and dwell/grace
//! hysteresis so brief focus flicker (Alt-Tab, notifications, OSDs) never causes retarget churn.

use std::collections::HashSet;
use std::sync::Arc;

use millivolt_shared::Clock;
use millivolt_win32::window::{
    ForegroundWindowInfo, is_process_alive, query_foreground_window, query_process_basename,
};

/// Default time a new foreground candidate must remain focused before retargeting (ms).
pub const DEFAULT_DWELL_MS: u64 = 1_500;

/// Default grace period to retain the active target when focus briefly jumps to an excluded
/// window (e.g. volume OSD, Alt-Tab switcher, notification) while the target is still alive.
pub const DEFAULT_LOST_FOCUS_GRACE_MS: u64 = 3_000;

/// Default case-insensitive list of non-game shell/desktop/utility executables to ignore.
pub const DEFAULT_EXCLUDED_EXES: &[&str] = &[
    // Millivolt's own binaries
    "millivolt.exe",
    "millivolt-cli.exe",
    "millivolt-overlay.exe",
    "millivolt-hw-service.exe",
    // Windows shell / system UI
    "explorer.exe",
    "dwm.exe",
    "csrss.exe",
    "searchhost.exe",
    "searchapp.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "lockapp.exe",
    "applicationframehost.exe",
    "textinputhost.exe",
    "taskmgr.exe",
    "snippingtool.exe",
    "screenclippinghost.exe",
    "systemsettings.exe",
    "msiexec.exe",
    // Terminals & IDEs
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "windowsterminal.exe",
    "conhost.exe",
    "code.exe",
    // Browsers, comms, launchers, overlays
    "msedge.exe",
    "chrome.exe",
    "firefox.exe",
    "brave.exe",
    "discord.exe",
    "steam.exe",
    "steamwebhelper.exe",
    "epicgameslauncher.exe",
    "battle.net.exe",
    "nvidia overlay.exe",
    "nvcontainer.exe",
    "presentmon.exe",
    "hwinfo64.exe",
    "hwinfo32.exe",
];

/// Default desktop/shell window classes to ignore.
pub const DEFAULT_EXCLUDED_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "MultitaskingViewFrame",
    "TaskListThumbnailWnd",
];

/// OS window/process query abstraction for deterministic unit testing.
pub trait ForegroundWindowProvider: Send + Sync {
    fn query_foreground(&self) -> Option<ForegroundWindowInfo>;
    fn query_process_name(&self, pid: u32) -> Option<String>;
    fn is_process_alive(&self, pid: u32) -> bool;
}

/// Real Win32 [`ForegroundWindowProvider`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32ForegroundProvider;

impl ForegroundWindowProvider for Win32ForegroundProvider {
    fn query_foreground(&self) -> Option<ForegroundWindowInfo> {
        query_foreground_window()
    }

    fn query_process_name(&self, pid: u32) -> Option<String> {
        query_process_basename(pid)
    }

    fn is_process_alive(&self, pid: u32) -> bool {
        is_process_alive(pid)
    }
}

/// Configuration for [`GameWatcher`].
#[derive(Clone, Debug)]
pub struct GameWatcherConfig {
    pub dwell_ms: u64,
    pub lost_focus_grace_ms: u64,
    pub excluded_exes: HashSet<String>,
    pub excluded_classes: HashSet<String>,
    pub self_pid: u32,
}

impl Default for GameWatcherConfig {
    fn default() -> Self {
        Self {
            dwell_ms: DEFAULT_DWELL_MS,
            lost_focus_grace_ms: DEFAULT_LOST_FOCUS_GRACE_MS,
            excluded_exes: DEFAULT_EXCLUDED_EXES
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
            excluded_classes: DEFAULT_EXCLUDED_CLASSES
                .iter()
                .map(|s| s.to_string())
                .collect(),
            self_pid: std::process::id(),
        }
    }
}

/// Currently watched target game/process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchedGame {
    pub pid: u32,
    pub exe_name: String,
}

#[derive(Clone, Debug)]
struct PendingCandidate {
    pid: u32,
    exe_name: String,
    first_seen_ms: u64,
}

/// Tracks the foreground game with exclusions, manual PID override, and anti-flicker hysteresis.
pub struct GameWatcher<P: ForegroundWindowProvider, C: Clock> {
    provider: P,
    clock: Arc<C>,
    config: GameWatcherConfig,
    manual_override_pid: Option<u32>,
    active: Option<WatchedGame>,
    pending: Option<PendingCandidate>,
    focus_lost_since_ms: Option<u64>,
}

impl<P: ForegroundWindowProvider, C: Clock> GameWatcher<P, C> {
    pub fn new(provider: P, clock: Arc<C>, config: GameWatcherConfig) -> Self {
        Self {
            provider,
            clock,
            config,
            manual_override_pid: None,
            active: None,
            pending: None,
            focus_lost_since_ms: None,
        }
    }

    /// Lock tracking to an explicit PID (bypasses exclusions and dwell hysteresis), or pass `None`
    /// to return to automatic foreground tracking.
    pub fn set_override_pid(&mut self, pid: Option<u32>) {
        self.manual_override_pid = pid;
        self.pending = None;
        self.focus_lost_since_ms = None;
        if pid.is_none() {
            self.active = None;
        }
    }

    pub fn override_pid(&self) -> Option<u32> {
        self.manual_override_pid
    }

    pub fn current_target(&self) -> Option<&WatchedGame> {
        self.active.as_ref()
    }

    fn is_eligible(&self, info: &ForegroundWindowInfo) -> bool {
        if info.pid == 0 || info.pid == self.config.self_pid {
            return false;
        }
        if info.is_tool_window || info.is_minimized {
            return false;
        }
        if self.config.excluded_classes.contains(&info.class_name) {
            return false;
        }
        let lower = info.exe_name.to_ascii_lowercase();
        !self.config.excluded_exes.contains(&lower)
    }

    /// Advance the watcher state machine and return the currently tracked target, if any.
    pub fn poll(&mut self) -> Option<WatchedGame> {
        let now_ms = self.clock.now_unix_ms();

        // 1. Manual PID override takes full precedence.
        if let Some(pid) = self.manual_override_pid {
            if !self.provider.is_process_alive(pid) {
                self.active = None;
                return None;
            }
            let same_active = self.active.as_ref().is_some_and(|a| a.pid == pid);
            if !same_active {
                let exe_name = self
                    .provider
                    .query_process_name(pid)
                    .unwrap_or_else(|| format!("pid-{pid}"));
                self.active = Some(WatchedGame { pid, exe_name });
            }
            return self.active.clone();
        }

        // 2. If the currently active process exited, drop it immediately (no grace delay).
        if let Some(ref active) = self.active
            && !self.provider.is_process_alive(active.pid)
        {
            self.active = None;
            self.focus_lost_since_ms = None;
        }

        // 3. Inspect current foreground window.
        let eligible_fg = self
            .provider
            .query_foreground()
            .filter(|info| self.is_eligible(info));

        match eligible_fg {
            Some(fg) => {
                // Still focused on our active target -> reset lost-focus & pending timers.
                if self.active.as_ref().is_some_and(|a| a.pid == fg.pid) {
                    self.pending = None;
                    self.focus_lost_since_ms = None;
                    return self.active.clone();
                }

                // Candidate differs from active target -> apply dwell hysteresis.
                match self.pending.as_ref() {
                    Some(cand) if cand.pid == fg.pid => {
                        if now_ms.saturating_sub(cand.first_seen_ms) >= self.config.dwell_ms {
                            self.active = Some(WatchedGame {
                                pid: cand.pid,
                                exe_name: cand.exe_name.clone(),
                            });
                            self.pending = None;
                            self.focus_lost_since_ms = None;
                        }
                    }
                    _ => {
                        if self.config.dwell_ms == 0 {
                            self.active = Some(WatchedGame {
                                pid: fg.pid,
                                exe_name: fg.exe_name,
                            });
                            self.pending = None;
                            self.focus_lost_since_ms = None;
                        } else {
                            self.pending = Some(PendingCandidate {
                                pid: fg.pid,
                                exe_name: fg.exe_name,
                                first_seen_ms: now_ms,
                            });
                        }
                    }
                }
            }
            None => {
                // Focus moved to an excluded/tool/shell window -> cancel any pending retarget.
                self.pending = None;
                if self.active.is_some() {
                    let since = *self.focus_lost_since_ms.get_or_insert(now_ms);
                    if now_ms.saturating_sub(since) >= self.config.lost_focus_grace_ms {
                        self.active = None;
                        self.focus_lost_since_ms = None;
                    }
                }
            }
        }

        self.active.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::MockClock;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MockForeground {
        fg: Mutex<Option<ForegroundWindowInfo>>,
        alive: Mutex<HashSet<u32>>,
        names: Mutex<std::collections::HashMap<u32, String>>,
    }

    impl MockForeground {
        fn set_fg(&self, info: Option<ForegroundWindowInfo>) {
            if let Some(ref i) = info {
                self.alive.lock().unwrap().insert(i.pid);
                self.names.lock().unwrap().insert(i.pid, i.exe_name.clone());
            }
            *self.fg.lock().unwrap() = info;
        }

        fn kill_pid(&self, pid: u32) {
            self.alive.lock().unwrap().remove(&pid);
        }
    }

    impl ForegroundWindowProvider for Arc<MockForeground> {
        fn query_foreground(&self) -> Option<ForegroundWindowInfo> {
            self.fg.lock().unwrap().clone()
        }

        fn query_process_name(&self, pid: u32) -> Option<String> {
            self.names.lock().unwrap().get(&pid).cloned()
        }

        fn is_process_alive(&self, pid: u32) -> bool {
            self.alive.lock().unwrap().contains(&pid)
        }
    }

    fn win(pid: u32, exe: &str) -> ForegroundWindowInfo {
        ForegroundWindowInfo {
            pid,
            exe_name: exe.into(),
            class_name: "GameWindowClass".into(),
            is_tool_window: false,
            is_minimized: false,
        }
    }

    #[test]
    fn dwell_hysteresis_ignores_brief_focus_flicker() {
        let mock = Arc::new(MockForeground::default());
        let clock = Arc::new(MockClock::new(100));
        let mut watcher =
            GameWatcher::new(Arc::clone(&mock), Arc::clone(&clock), Default::default());

        // Game A appears -> must dwell 1500 ms before becoming active.
        mock.set_fg(Some(win(1001, "Hades2.exe")));
        assert_eq!(watcher.poll(), None);

        clock.advance_ms(1_000);
        assert_eq!(watcher.poll(), None);

        clock.advance_ms(500);
        assert_eq!(
            watcher.poll(),
            Some(WatchedGame {
                pid: 1001,
                exe_name: "Hades2.exe".into()
            })
        );

        // Brief 800 ms flicker to another app B then back to Game A -> never retargets.
        mock.set_fg(Some(win(2002, "OtherApp.exe")));
        clock.advance_ms(800);
        assert_eq!(watcher.poll().unwrap().pid, 1001);

        mock.set_fg(Some(win(1001, "Hades2.exe")));
        clock.advance_ms(200);
        assert_eq!(watcher.poll().unwrap().pid, 1001);
    }

    #[test]
    fn excluded_windows_and_grace_period_preserve_target_until_timeout_or_exit() {
        let mock = Arc::new(MockForeground::default());
        let clock = Arc::new(MockClock::new(100));
        let mut watcher =
            GameWatcher::new(Arc::clone(&mock), Arc::clone(&clock), Default::default());

        // Excluded explorer.exe is never targeted even after long dwell.
        mock.set_fg(Some(win(500, "explorer.exe")));
        assert_eq!(watcher.poll(), None);
        clock.advance_ms(5_000);
        assert_eq!(watcher.poll(), None);

        // Target Game A.
        mock.set_fg(Some(win(1001, "Cyberpunk2077.exe")));
        assert_eq!(watcher.poll(), None);
        clock.advance_ms(1_500);
        assert_eq!(watcher.poll().unwrap().pid, 1001);

        // Focus jumps to Discord (excluded) for 2000 ms (< 3000 ms grace) -> target stays 1001.
        mock.set_fg(Some(win(777, "Discord.exe")));
        assert_eq!(watcher.poll().unwrap().pid, 1001);
        clock.advance_ms(2_000);
        assert_eq!(watcher.poll().unwrap().pid, 1001);

        // Remaining on Discord past 3000 ms grace -> clears target.
        clock.advance_ms(1_100);
        assert_eq!(watcher.poll(), None);

        // Re-acquire Game A, then kill it -> clears immediately (no grace delay).
        mock.set_fg(Some(win(1001, "Cyberpunk2077.exe")));
        assert_eq!(watcher.poll(), None);
        clock.advance_ms(1_500);
        assert_eq!(watcher.poll().unwrap().pid, 1001);

        mock.kill_pid(1001);
        mock.set_fg(Some(win(500, "explorer.exe")));
        assert_eq!(watcher.poll(), None);
    }

    #[test]
    fn manual_pid_override_bypasses_exclusions_and_dwell() {
        let mock = Arc::new(MockForeground::default());
        let clock = Arc::new(MockClock::new(100));
        let mut watcher =
            GameWatcher::new(Arc::clone(&mock), Arc::clone(&clock), Default::default());

        mock.set_fg(Some(win(500, "explorer.exe")));
        watcher.set_override_pid(Some(500));
        assert_eq!(
            watcher.poll(),
            Some(WatchedGame {
                pid: 500,
                exe_name: "explorer.exe".into()
            })
        );

        // When overridden PID exits, watcher reports None cleanly.
        mock.kill_pid(500);
        assert_eq!(watcher.poll(), None);
    }
}
