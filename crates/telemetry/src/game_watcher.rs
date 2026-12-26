//! Foreground-game watcher with non-game exclusions, manual PID override, and dwell/grace
//! hysteresis so brief focus flicker (Alt-Tab, notifications, OSDs) never causes retarget churn.

use std::collections::HashSet;
use std::sync::Arc;

use millivolt_shared::Clock;
use millivolt_win32::monitor::is_indirect_display;
use millivolt_win32::window::{
    ForegroundWindowInfo, foreground_pid, fullscreen_monitors_of_process, is_process_alive,
    query_foreground_window, query_process_basename,
};

/// Default time a new foreground candidate must remain focused before retargeting (ms).
pub const DEFAULT_DWELL_MS: u64 = 1_500;

/// Optional grace period constant for callers that want tracking to drop after focus moves to an
/// excluded window. By default [`GameWatcherConfig::lost_focus_grace_ms`] is `None` (sticky while
/// the tracked game process remains alive) so borderless games keep feeding the frametime graph
/// when the user clicks Discord, a browser, OBS, or a second monitor.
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
    "t3 code.exe",
    "t3-code.exe",
    "notepad.exe",
    "notepad++.exe",
    "obsidian.exe",
    // Browsers, comms, streaming, launchers, overlays
    "msedge.exe",
    "chrome.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "operagx.exe",
    "zen.exe",
    "discord.exe",
    "slack.exe",
    "teams.exe",
    "ms-teams.exe",
    "teamspeak.exe",
    "telegram.exe",
    "spotify.exe",
    "vlc.exe",
    "obs64.exe",
    "obs32.exe",
    "streamlabs obs.exe",
    "steam.exe",
    "steamwebhelper.exe",
    "steamservice.exe",
    "steamerrorreporter.exe",
    "epicgameslauncher.exe",
    "battle.net.exe",
    "nvidia overlay.exe",
    "nvcontainer.exe",
    "presentmon.exe",
    "hwinfo64.exe",
    "hwinfo32.exe",
    "rtss.exe",
    "msiafterburner.exe",
    "capframex.exe",
];

/// Default case-insensitive executable name prefixes for desktop/shell/browser/IDE/streaming apps
/// whose builds include channel suffixes (e.g. `T3 Code (Beta).exe`, `DiscordPTB.exe`, `OBS64.exe`).
pub const DEFAULT_EXCLUDED_EXE_PREFIXES: &[&str] = &[
    "millivolt",
    "t3 code",
    "t3-code",
    "discord",
    "obs",
    "streamdeck",
    "elgato",
    "msedge",
    "chrome",
    "firefox",
    "brave",
    "opera",
    "vivaldi",
    "zen",
    "cursor",
    "windsurf",
    "antigravity",
    "nvidia ",
    "steam",
    "epicgames",
    "battle.net",
    "hwinfo",
    "presentmon",
    "openconsole",
    "windowsterminal",
    "powershell",
    "pwsh",
    "notepad",
    "spotify",
    "slack",
    "teams",
    "ms-teams",
    "telegram",
    "devenv",
    "edgegameassist",
];

/// Short word prefixes that can start real game names (for example `ZenlessZoneZero.exe` or
/// `SteamWorldDig.exe`) require a non-letter immediately after the prefix.
const WORD_BOUNDARY_PREFIXES: &[&str] = &["obs", "brave", "opera", "zen", "steam", "teams"];

fn matches_excluded_prefix(lower: &str, prefix: &str) -> bool {
    let Some(rest) = lower.strip_prefix(prefix) else {
        return false;
    };
    if WORD_BOUNDARY_PREFIXES.contains(&prefix) {
        !rest.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
    } else {
        true
    }
}

/// Default desktop/shell window classes to ignore.
pub const DEFAULT_EXCLUDED_CLASSES: &[&str] = &[
    // Standard dialog boxes: installer and uninstaller wizards (NSIS's uninstaller runs from
    // %TEMP% as `Un.exe`, so no executable name catches it), message boxes and system dialogs.
    // Without PresentMon the watcher alone decides, and these must never show the overlay.
    "#32770",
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
    /// Only the process that owns the focused window.
    fn focused_pid(&self) -> Option<u32> {
        self.query_foreground().map(|window| window.pid)
    }
    fn query_process_name(&self, pid: u32) -> Option<String>;
    fn is_process_alive(&self, pid: u32) -> bool;
    /// Whether a window of `pid` covers a whole virtual (indirect) display. PresentMon follows
    /// frames to the screen and never completes them on such a display.
    fn fills_indirect_display(&self, _pid: u32) -> bool {
        false
    }
}

/// Real Win32 [`ForegroundWindowProvider`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32ForegroundProvider;

impl ForegroundWindowProvider for Win32ForegroundProvider {
    fn query_foreground(&self) -> Option<ForegroundWindowInfo> {
        query_foreground_window()
    }

    fn focused_pid(&self) -> Option<u32> {
        foreground_pid()
    }

    fn query_process_name(&self, pid: u32) -> Option<String> {
        query_process_basename(pid)
    }

    fn is_process_alive(&self, pid: u32) -> bool {
        is_process_alive(pid)
    }

    fn fills_indirect_display(&self, pid: u32) -> bool {
        fullscreen_monitors_of_process(pid)
            .into_iter()
            .any(|m| is_indirect_display(m) == Some(true))
    }
}

/// Configuration for [`GameWatcher`].
#[derive(Clone, Debug)]
pub struct GameWatcherConfig {
    pub dwell_ms: u64,
    /// Optional timeout before dropping an alive tracked game when focus stays on excluded windows.
    /// `None` (default) keeps the tracked game active while alive so the frametime graph remains
    /// live when the game is out of focus.
    pub lost_focus_grace_ms: Option<u64>,
    pub excluded_exes: HashSet<String>,
    pub excluded_exe_prefixes: Vec<String>,
    pub excluded_classes: HashSet<String>,
    /// Lowercase executable names the user marked "Not a game" (Settings / Overlay Builder).
    pub user_excluded_exes: HashSet<String>,
    pub self_pid: u32,
}

impl Default for GameWatcherConfig {
    fn default() -> Self {
        Self {
            dwell_ms: DEFAULT_DWELL_MS,
            lost_focus_grace_ms: None,
            excluded_exes: DEFAULT_EXCLUDED_EXES
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
            excluded_exe_prefixes: DEFAULT_EXCLUDED_EXE_PREFIXES
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
            excluded_classes: DEFAULT_EXCLUDED_CLASSES
                .iter()
                .map(|s| s.to_string())
                .collect(),
            user_excluded_exes: HashSet::new(),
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

    /// Drop all observed game state while retaining the user's PID preference.
    pub(crate) fn clear_tracking(&mut self) {
        self.active = None;
        self.pending = None;
        self.focus_lost_since_ms = None;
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

    /// Replace the user's "Not a game" list. If the currently tracked process is now excluded,
    /// tracking drops it immediately (instead of staying sticky until it exits).
    pub fn set_user_excluded_exes(&mut self, exes: impl IntoIterator<Item = String>) {
        self.config.user_excluded_exes = exes.into_iter().map(|e| e.to_ascii_lowercase()).collect();
        if self.manual_override_pid.is_some() {
            return;
        }
        if self
            .active
            .as_ref()
            .is_some_and(|a| self.is_user_excluded(&a.exe_name))
        {
            self.active = None;
            self.focus_lost_since_ms = None;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| self.is_user_excluded(&p.exe_name))
        {
            self.pending = None;
        }
    }

    /// Whether `exe_name` is on the user's "Not a game" list.
    pub fn is_user_excluded(&self, exe_name: &str) -> bool {
        self.config
            .user_excluded_exes
            .contains(&exe_name.to_ascii_lowercase())
    }

    pub fn override_pid(&self) -> Option<u32> {
        self.manual_override_pid
    }

    pub fn current_target(&self) -> Option<&WatchedGame> {
        self.active.as_ref()
    }

    pub fn dwell_ms(&self) -> u64 {
        self.config.dwell_ms
    }

    /// Check whether `pid` is still a running process via the underlying provider.
    pub fn is_process_alive(&self, pid: u32) -> bool {
        self.provider.is_process_alive(pid)
    }

    /// The process that owns the focused window, whether or not it can be a game.
    pub fn focused_pid(&self) -> Option<u32> {
        self.provider.focused_pid()
    }

    /// Whether a window of `pid` covers a whole virtual display, where PresentMon has no frames.
    pub fn fills_indirect_display(&self, pid: u32) -> bool {
        self.provider.fills_indirect_display(pid)
    }

    /// Query the current foreground window if it passes basic exclusions (tool windows, shell,
    /// browsers/overlays), without mutating watcher state. Used by [`crate::TelemetryHub`] for
    /// PresentMon-verified game promotion & retargeting so arbitrary non-presenting desktop apps
    /// never steal tracking even when not on any blocklist.
    pub fn query_eligible_foreground(&self) -> Option<WatchedGame> {
        let info = self.provider.query_foreground()?;
        if !self.is_eligible(&info) {
            return None;
        }
        Some(WatchedGame {
            pid: info.pid,
            exe_name: info.exe_name,
        })
    }

    /// Resolve a process basename by PID (used for manual PID overrides).
    pub fn query_process_name(&self, pid: u32) -> Option<String> {
        self.provider.query_process_name(pid)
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
        if self.config.excluded_exes.contains(&lower)
            || self.config.user_excluded_exes.contains(&lower)
        {
            return false;
        }
        !self
            .config
            .excluded_exe_prefixes
            .iter()
            .any(|prefix| matches_excluded_prefix(&lower, prefix))
    }

    /// Advance the watcher state machine and return the currently tracked target, if any.
    pub fn poll(&mut self) -> Option<WatchedGame> {
        let now_ms = self.clock.monotonic_ms();

        // 1. Manual PID override takes full precedence while the process is alive; once it
        //    exits, clear the override so automatic game detection resumes.
        if let Some(pid) = self.manual_override_pid {
            if !self.provider.is_process_alive(pid) {
                self.manual_override_pid = None;
                self.active = None;
            } else {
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
                if self.active.is_some()
                    && let Some(grace_ms) = self.config.lost_focus_grace_ms
                {
                    let since = *self.focus_lost_since_ms.get_or_insert(now_ms);
                    if now_ms.saturating_sub(since) >= grace_ms {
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
    fn default_sticky_tracking_keeps_unfocused_game_alive_until_exit() {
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

        // Focus moves to Discord / OBS / T3 Code (Beta) for 60s -> target stays 1001.
        mock.set_fg(Some(win(777, "Discord.exe")));
        clock.advance_ms(20_000);
        assert_eq!(watcher.poll().unwrap().pid, 1001);

        mock.set_fg(Some(win(778, "obs64.exe")));
        clock.advance_ms(20_000);
        assert_eq!(watcher.poll().unwrap().pid, 1001);

        mock.set_fg(Some(win(779, "T3 Code (Beta).exe")));
        clock.advance_ms(20_000);
        assert_eq!(watcher.poll().unwrap().pid, 1001);

        // Once Game A exits -> clears immediately (no delay).
        mock.kill_pid(1001);
        assert_eq!(watcher.poll(), None);
    }

    #[test]
    fn optional_grace_period_drops_unfocused_target_after_timeout() {
        let mock = Arc::new(MockForeground::default());
        let clock = Arc::new(MockClock::new(100));
        let cfg = GameWatcherConfig {
            lost_focus_grace_ms: Some(DEFAULT_LOST_FOCUS_GRACE_MS),
            ..Default::default()
        };
        let mut watcher = GameWatcher::new(Arc::clone(&mock), Arc::clone(&clock), cfg);

        mock.set_fg(Some(win(1001, "Cyberpunk2077.exe")));
        assert_eq!(watcher.poll(), None);
        clock.advance_ms(1_500);
        assert_eq!(watcher.poll().unwrap().pid, 1001);

        // Focus jumps to Discord for 2000 ms (< 3000 ms grace) -> target stays 1001.
        mock.set_fg(Some(win(777, "Discord.exe")));
        assert_eq!(watcher.poll().unwrap().pid, 1001);
        clock.advance_ms(2_000);
        assert_eq!(watcher.poll().unwrap().pid, 1001);

        // Past 3000 ms grace -> clears target.
        clock.advance_ms(1_100);
        assert_eq!(watcher.poll(), None);
    }

    #[test]
    fn user_excluded_exe_is_never_tracked_and_drops_active_target() {
        let clock = Arc::new(MockClock::new(1_000));
        let provider = Arc::new(MockForeground::default());
        provider.set_fg(Some(win(77, "RecompLauncher.exe")));
        let mut watcher = GameWatcher::new(
            Arc::clone(&provider),
            Arc::clone(&clock),
            GameWatcherConfig {
                dwell_ms: 0,
                ..GameWatcherConfig::default()
            },
        );
        assert_eq!(watcher.poll().map(|g| g.pid), Some(77));

        // Marking it "Not a game" drops it at once, even though it is still alive and focused.
        watcher.set_user_excluded_exes(["recomplauncher.exe".to_string()]);
        assert!(watcher.current_target().is_none());
        assert!(watcher.poll().is_none());
        assert!(watcher.query_eligible_foreground().is_none());

        // Removing it from the list makes it eligible again.
        watcher.set_user_excluded_exes(Vec::<String>::new());
        assert_eq!(watcher.poll().map(|g| g.pid), Some(77));
    }

    #[test]
    fn dialog_windows_are_never_tracked_and_keep_a_running_game() {
        let mock = Arc::new(MockForeground::default());
        let clock = Arc::new(MockClock::new(100));
        let mut watcher =
            GameWatcher::new(Arc::clone(&mock), Arc::clone(&clock), Default::default());
        // Millivolt's own uninstaller, as observed in Windows Sandbox: NSIS copies it to %TEMP%
        // and runs it as `Un.exe`, a standard dialog window.
        let dialog = |pid: u32, exe: &str| ForegroundWindowInfo {
            class_name: "#32770".into(),
            ..win(pid, exe)
        };

        mock.set_fg(Some(dialog(900, "Un.exe")));
        assert_eq!(watcher.poll(), None);
        clock.advance_ms(10_000);
        assert_eq!(watcher.poll(), None);
        assert!(watcher.query_eligible_foreground().is_none());

        // A game that shows a message box keeps being tracked.
        mock.set_fg(Some(win(1001, "Hades2.exe")));
        assert_eq!(watcher.poll(), None);
        clock.advance_ms(1_500);
        assert_eq!(watcher.poll().unwrap().pid, 1001);
        mock.set_fg(Some(dialog(1001, "Hades2.exe")));
        clock.advance_ms(5_000);
        assert_eq!(watcher.poll().unwrap().pid, 1001);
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

    #[test]
    fn short_app_prefixes_do_not_hide_games_starting_with_the_same_word() {
        let mock = Arc::new(MockForeground::default());
        let clock = Arc::new(MockClock::new(100));
        let watcher = GameWatcher::new(Arc::clone(&mock), Arc::clone(&clock), Default::default());

        for game in [
            "ZenlessZoneZero.exe",
            "SteamWorldDig.exe",
            "BravelyDefault2.exe",
            "Observer.exe",
            "Operencia.exe",
            "Teamster.exe",
        ] {
            mock.set_fg(Some(win(2000, game)));
            assert!(
                watcher.query_eligible_foreground().is_some(),
                "{game} should be detected as a game"
            );
        }

        for app in [
            "zen.exe",
            "zen-browser.exe",
            "obs64.exe",
            "obs-browser-page.exe",
            "steam.exe",
            "steamwebhelper.exe",
            "steamservice.exe",
            "brave.exe",
            "opera.exe",
            "operagx.exe",
            "teams.exe",
            "ms-teams.exe",
            // Until v1.3.1 the prefixes `obs` and `teams` covered these two by chance.
            "Obsidian.exe",
            "TeamSpeak.exe",
        ] {
            mock.set_fg(Some(win(2001, app)));
            assert!(
                watcher.query_eligible_foreground().is_none(),
                "{app} should remain excluded"
            );
        }
    }

    #[test]
    fn exited_manual_pid_clears_itself_and_resumes_automatic_detection() {
        let clock = Arc::new(MockClock::new(1_000));
        let mock = Arc::new(MockForeground::default());
        let mut watcher = GameWatcher::new(
            Arc::clone(&mock),
            Arc::clone(&clock),
            GameWatcherConfig {
                dwell_ms: 0,
                ..Default::default()
            },
        );
        mock.set_fg(Some(win(5000, "ManualApp.exe")));
        watcher.set_override_pid(Some(5000));
        assert_eq!(watcher.poll().map(|g| g.pid), Some(5000));

        // Process 5000 exits while game 6000 is in the foreground.
        mock.kill_pid(5000);
        mock.set_fg(Some(win(6000, "EldenRing.exe")));
        let next = watcher.poll();
        assert_eq!(watcher.override_pid(), None);
        assert_eq!(next.map(|g| g.pid), Some(6000));
    }
}
