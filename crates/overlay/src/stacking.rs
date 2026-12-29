//! Where the overlay stands among the other windows.
//!
//! In **In games** mode it belongs to the game: on top of everything, unless another window
//! covers it while the game doesn't have the focus. Then it stands just above the game's window,
//! so that window covers the overlay as it covers the game. Only the overlay's own window is ever
//! moved.
//!
//! It goes no lower than it must: Windows raises a game that is clicked, and an overlay just above
//! it is behind the game until the next look, which is seen as a blink.
//!
//! A game in a window has the overlay inside that window, and the overlay moves along with it
//! ([`Stacking::windowed_area`]).
//!
//! When the game's window closes or is minimized, the overlay goes with it at once, unless the
//! game has another window in view: some open and close extra ones while they start. The desktop
//! app notices all this too, but only at its next reading, up to half a second later.
//!
//! Windows tells other processes about these changes only through event hooks, which Millivolt
//! doesn't use, so the overlay looks at both windows each time it wakes.

use millivolt_win32::window::{
    WindowedArea, is_snipping_surface, is_task_switcher, is_window_in_view, windowed_area,
    windows_of_process,
};
use tracing::warn;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWINDOWATTRIBUTE, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDFIRST, GW_HWNDNEXT, GW_HWNDPREV, GWL_EXSTYLE, GetForegroundWindow, GetWindow,
    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST,
    IsIconic, IsWindowVisible, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    SetWindowPos, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

/// Longest wait before the next look at the game's window and the focused one. The overlay has to
/// follow both at once, or it is seen without its game or behind it.
const CHECK_MS: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// Above every window.
    Top,
    /// Right above the game's window.
    AboveGame,
}

#[derive(Clone, Copy, Debug)]
struct Look {
    /// The window that had the focus.
    focused: isize,
    place: Place,
    /// The place holds until the focus changes.
    settled: bool,
}

/// Keeps the overlay's window where it belongs.
#[derive(Debug, Default)]
pub struct Stacking {
    /// The game window last reported by the desktop app, so a temporary switch to a secondary
    /// window returns to the primary one once it is back in view.
    hub_game: Option<isize>,
    game: Option<isize>,
    /// The process that owns the game's window.
    game_pid: u32,
    last: Option<Look>,
}

impl Stacking {
    /// The game's window to stay with, or `None` to stay above every window.
    pub fn set_game(&mut self, game: Option<isize>) {
        self.hub_game = game;
        self.follow_game(game);
    }

    fn follow_game(&mut self, game: Option<isize>) {
        if self.game != game {
            self.game = game;
            self.game_pid = game.map_or(0, |g| process_of(HWND(g as *mut core::ffi::c_void)));
            self.last = None;
        }
    }

    /// Whether the game has left the screen: its window is closed, hidden or minimized, and it has
    /// no other window to stay with. `false` without a game.
    pub fn game_gone(&mut self) -> bool {
        let Some(game) = self.game else {
            return false;
        };
        if let Some(hub) = self.hub_game
            && hub != game
            && is_window_in_view(hub)
        {
            self.follow_game(Some(hub));
            return false;
        }
        if is_window_in_view(game) {
            return false;
        }
        match windows_of_process(self.game_pid).main {
            Some(other) => {
                self.follow_game(Some(other.window));
                false
            }
            None => true,
        }
    }

    /// Where the game draws if it runs in a window; `None` if it covers its display.
    pub fn windowed_area(&self) -> Option<WindowedArea> {
        self.game.and_then(windowed_area)
    }

    /// How long the overlay may sleep before the next look at the windows, or `None` for as long
    /// as it likes.
    pub fn longest_wait_ms(&self) -> Option<u32> {
        self.game.map(|_| CHECK_MS)
    }

    /// Forget the last place, because the window was hidden.
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Move the overlay if it isn't where it belongs. With the game in focus that is looked at
    /// only when the focus changes; otherwise each time, because windows move and open, and
    /// Windows reports the new focus a moment before it brings that window forward.
    pub fn update(&mut self, overlay: HWND) {
        // SAFETY: `GetForegroundWindow` has no preconditions.
        let focused = unsafe { GetForegroundWindow() };
        let id = focused.0 as isize;
        let game = self.game.map(|g| HWND(g as *mut core::ffi::c_void));
        let changed = self.last.is_none_or(|last| last.focused != id);
        let buried = game.is_some_and(|g| {
            self.last.is_some_and(|last| last.place == Place::Top) && window_above(overlay, g)
        });
        if !changed && !buried && self.last.is_some_and(|last| last.settled) {
            return;
        }
        // No window has the focus in the middle of a switch: wait for the next one.
        if game.is_some() && focused.is_invalid() && self.last.is_some() && !buried {
            return;
        }
        // An overlay on another display than the game has no game under it and stays on top.
        let below_others = game.filter(|&game| {
            let pid = process_of(game);
            // SAFETY: Both calls accept any handle and only read.
            let same_display = unsafe {
                MonitorFromWindow(overlay, MONITOR_DEFAULTTONEAREST)
                    == MonitorFromWindow(game, MONITOR_DEFAULTTONEAREST)
            };
            pid != 0 && process_of(focused) != pid && same_display
        });
        // Win+Shift+S and Alt+Tab already sit above us. Do not lower the HUD behind the game
        // or raise it over the system surface. Recheck when focus returns.
        if changed
            && below_others.is_some()
            && !buried
            && let Some(last) = self.last
            && (is_snipping_surface(id) || is_task_switcher(id))
        {
            self.last = Some(Look {
                focused: id,
                settled: true,
                ..last
            });
            return;
        }
        let covered = below_others.filter(|&game| {
            // The window that just got the focus is about to come forward.
            covered(overlay, game, process_of(game)) || (changed && covers(focused, overlay))
        });
        let place = if covered.is_some() {
            Place::AboveGame
        } else {
            Place::Top
        };
        let moved = match covered {
            Some(game) => put_above(overlay, game, insert_after),
            None if changed || buried || self.last.is_none_or(|last| last.place != place) => {
                insert_after(overlay, HWND_TOPMOST)
            }
            None => Ok(()),
        };
        if let Err(error) = moved
            && changed
        {
            warn!(%error, ?place, "could not change the overlay's place in the window order");
        }
        self.last = Some(Look {
            focused: id,
            place,
            settled: below_others.is_none(),
        });
    }
}

/// Whether `target` currently stands above `overlay` in the Z-order.
fn window_above(overlay: HWND, target: HWND) -> bool {
    // SAFETY: Reads the window order; there is none above the first window.
    let mut prev = unsafe { GetWindow(overlay, GW_HWNDPREV) };
    for _ in 0..MOST_WINDOWS {
        let Ok(hwnd) = prev else {
            return false;
        };
        if hwnd == target {
            return true;
        }
        // SAFETY: As above.
        prev = unsafe { GetWindow(hwnd, GW_HWNDPREV) };
    }
    false
}

/// Whether a window above `game`, of another program than `game_pid`, covers part of `overlay`.
fn covered(overlay: HWND, game: HWND, game_pid: u32) -> bool {
    // SAFETY: Reads the window order; there is none after the last window.
    let mut next = unsafe { GetWindow(overlay, GW_HWNDFIRST) };
    for _ in 0..MOST_WINDOWS {
        let Ok(hwnd) = next else {
            return false;
        };
        if hwnd == game {
            return false;
        }
        if hwnd != overlay && covers(hwnd, overlay) && process_of(hwnd) != game_pid {
            return true;
        }
        // SAFETY: As above.
        next = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
    }
    false
}

/// Whether the user can see `hwnd` where the overlay is. Click-through windows are other overlays,
/// which cover nothing.
fn covers(hwnd: HWND, overlay: HWND) -> bool {
    if !in_view(hwnd) {
        return false;
    }
    // SAFETY: Reads a window style; a stale handle gives 0.
    let style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if style & WS_EX_TRANSPARENT.0 != 0 {
        return false;
    }
    let (mut window, mut own) = (RECT::default(), RECT::default());
    // SAFETY: Both write to a local rectangle.
    if unsafe { GetWindowRect(hwnd, &mut window).and(GetWindowRect(overlay, &mut own)) }.is_err()
        || !overlap(&window, &own)
    {
        return false;
    }
    // Windows keeps some windows open but hidden, such as those on another virtual desktop.
    if dwm_attribute::<u32>(hwnd, DWMWA_CLOAKED).is_some_and(|cloaked| cloaked != 0) {
        return false;
    }
    // Without the invisible border, which reaches into the next display when it is maximized.
    dwm_attribute::<RECT>(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS)
        .is_none_or(|visible| overlap(&visible, &own))
}

fn overlap(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/// `T` must be the type that `attribute` is documented to have.
fn dwm_attribute<T: Copy + Default>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE) -> Option<T> {
    let mut value = T::default();
    // SAFETY: Writes at most `size_of::<T>()` bytes to a local value; any handle is accepted.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            attribute,
            (&raw mut value).cast(),
            size_of::<T>() as u32,
        )
    }
    .ok()?;
    Some(value)
}

fn process_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: Reads the window's process ID; a stale or null handle leaves `pid` at 0.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// Whether a window is shown and not minimized. A closed window isn't.
fn in_view(hwnd: HWND) -> bool {
    // SAFETY: Both calls accept any handle and only read.
    unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() }
}

fn is_topmost(hwnd: HWND) -> bool {
    // SAFETY: Reads a window style; a stale handle gives 0.
    unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// Most windows to look at above a game, in case the order changes during the walk.
const MOST_WINDOWS: usize = 1_000;

/// Puts `overlay` right above `game`, or as close above it as Windows allows, without touching
/// the game's window. Does nothing if it stands there already.
///
/// Windows refuses a place below a window of a program with more rights. Many games run as
/// administrator, and so do the hidden helper windows right above theirs, so the walk goes up to
/// the first window that Windows accepts.
fn put_above(
    overlay: HWND,
    game: HWND,
    insert_after: impl Fn(HWND, HWND) -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    let topmost = is_topmost(game);
    // SAFETY: Reads the window order; there is none above the first window.
    let above = |hwnd| unsafe { GetWindow(hwnd, GW_HWNDPREV) }.unwrap_or_default();
    let mut next = above(game);
    for _ in 0..MOST_WINDOWS {
        let candidate = next;
        if candidate.is_invalid() || is_topmost(candidate) != topmost {
            break;
        }
        if candidate == overlay {
            return Ok(());
        }
        // Read first: a window that closes during the attempt no longer has a place.
        next = above(candidate);
        if insert_after(overlay, candidate).is_ok() {
            return Ok(());
        }
    }
    // Nothing of the game's kind, topmost or normal, takes the overlay: it becomes the first.
    insert_after(overlay, HWND_TOPMOST)?;
    if !topmost {
        // Moves only a window that is topmost, to the first place below those.
        insert_after(overlay, HWND_NOTOPMOST)?;
    }
    Ok(())
}

fn insert_after(overlay: HWND, after: HWND) -> windows::core::Result<()> {
    // SAFETY: Moves only our own window in the order; the flags keep its place, size and focus.
    unsafe {
        SetWindowPos(
            overlay,
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::StationsAndDesktops::{
        CreateDesktopW, DESKTOP_CONTROL_FLAGS, SetThreadDesktop,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GWL_STYLE, GetSystemMetrics, HWND_TOP, SM_CXSCREEN,
        SM_CYSCREEN, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOZORDER, SetWindowLongW,
        ShowWindow, WINDOW_EX_STYLE, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::w;

    /// Real windows, on a desktop of their own that nobody sees. No window has the focus there.
    #[test]
    fn the_overlay_stays_on_top_until_a_window_covers_it() {
        own_desktop(w!("MillivoltCoveringTest"));
        let window = |ex: WINDOW_EX_STYLE, x: i32| {
            // SAFETY: A plain window of a system class.
            unsafe {
                CreateWindowExW(
                    ex,
                    w!("STATIC"),
                    None,
                    WS_POPUP | WS_VISIBLE,
                    x,
                    0,
                    100,
                    100,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap()
        };
        let move_to = |hwnd: HWND, x: i32| {
            // SAFETY: Moves the test's own window.
            unsafe {
                SetWindowPos(hwnd, None, x, 0, 100, 100, SWP_NOACTIVATE | SWP_NOZORDER).unwrap();
            }
        };
        let plain = WINDOW_EX_STYLE(0);
        let behind = window(plain, 0);
        let game = window(plain, 0);
        let other = window(plain, 100);
        let click_through = window(WS_EX_TOPMOST | WS_EX_TRANSPARENT, 0);
        let overlay = window(crate::window::OVERLAY_EX_STYLE, 0);
        // The test's windows share a process, so none is taken for the game's own here.
        let covered = || covered(overlay, game, 0);
        assert!(
            covers(behind, overlay) && !covered(),
            "only behind the game"
        );
        assert!(!covers(other, overlay), "next to it");
        assert!(covers(game, overlay) && !covers(click_through, overlay));
        move_to(other, 99);
        assert!(covered(), "one pixel over it");
        assert!(
            !super::covered(overlay, game, std::process::id()),
            "the game's own"
        );
        // SAFETY: The test's own window.
        unsafe {
            let _ = ShowWindow(other, SW_SHOWMINNOACTIVE);
        }
        assert!(!covered(), "minimized");

        // A game that is clicked is raised, and the overlay is still above it.
        insert_after(overlay, HWND_TOPMOST).unwrap();
        insert_after(game, HWND_TOP).unwrap();
        assert!(is_topmost(overlay) && !is_topmost(game));
    }

    /// Gives this thread a desktop of its own that nobody sees.
    fn own_desktop(name: windows::core::PCWSTR) {
        // SAFETY: Runs before the thread has any window; the desktop goes with the process.
        unsafe {
            let desktop = CreateDesktopW(
                name,
                None,
                None,
                DESKTOP_CONTROL_FLAGS(0),
                0x1000_0000, // GENERIC_ALL
                None,
            )
            .unwrap();
            SetThreadDesktop(desktop).unwrap();
        }
    }

    /// Real windows, on a desktop of their own that nobody sees.
    #[test]
    fn the_overlay_leaves_with_the_game() {
        own_desktop(w!("MillivoltClosingTest"));
        let mut stacking = Stacking::default();
        assert!(!stacking.game_gone());
        assert_eq!(stacking.longest_wait_ms(), None);
        let window = |ex: WINDOW_EX_STYLE| {
            // SAFETY: A plain hidden window of a system class.
            unsafe {
                CreateWindowExW(
                    ex,
                    w!("STATIC"),
                    None,
                    WS_POPUP,
                    0,
                    0,
                    200,
                    200,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap()
        };
        let game = window(WINDOW_EX_STYLE(0));
        // SAFETY: The test's own windows, on this thread.
        unsafe {
            stacking.set_game(Some(game.0 as isize));
            assert!(stacking.game_gone(), "hidden");
            let _ = ShowWindow(game, SW_SHOWNOACTIVATE);
            assert!(!stacking.game_gone());
            let _ = ShowWindow(game, SW_SHOWMINNOACTIVE);
            assert!(stacking.game_gone(), "minimized");
            let _ = ShowWindow(game, SW_SHOWNOACTIVATE);
            assert!(!stacking.game_gone());

            // An extra window of the game closes: the overlay stays, now with the game's main one.
            let extra = window(WINDOW_EX_STYLE(0));
            let _ = ShowWindow(extra, SW_SHOWNOACTIVATE);
            stacking.set_game(Some(extra.0 as isize));
            DestroyWindow(extra).unwrap();
            assert!(!stacking.game_gone());
            assert_eq!(stacking.game, Some(game.0 as isize));

            // A tool window left behind doesn't keep the overlay.
            let tool = window(WS_EX_TOOLWINDOW);
            let _ = ShowWindow(tool, SW_SHOWNOACTIVATE);
            DestroyWindow(game).unwrap();
            assert!(stacking.game_gone(), "closed");
        }
        stacking.set_game(None);
        assert!(!stacking.game_gone());
    }

    /// Real windows, on a desktop of their own that nobody sees.
    #[test]
    fn a_game_in_a_window_has_the_overlay_inside() {
        own_desktop(w!("MillivoltWindowedTest"));
        // SAFETY: Reads the size of the main display.
        let screen = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        // SAFETY: Plain windows of a system class.
        let window = |style, x, y, width, height| unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                style | WS_VISIBLE,
                x,
                y,
                width,
                height,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let game = window(WS_OVERLAPPEDWINDOW, 100, 100, 500, 400);
        let mut stacking = Stacking::default();
        assert_eq!(stacking.windowed_area(), None);
        stacking.set_game(Some(game.0 as isize));
        let first = stacking.windowed_area().unwrap().area;
        assert!(first.left > 100 && first.right < 600 && first.bottom < 500);
        assert!(first.top > 100 + 20, "below the title bar");
        assert!(first.width() > 400 && first.height() > 300);

        // It moves along, and stays on the display when the window doesn't.
        let move_to = |x, y, width, height| {
            // SAFETY: Moves the test's own window.
            unsafe {
                SetWindowPos(
                    game,
                    None,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                )
                .unwrap();
            }
        };
        move_to(130, 90, 500, 400);
        let moved = stacking.windowed_area().unwrap().area;
        assert_eq!((moved.left, moved.top), (first.left + 30, first.top - 10));
        assert_eq!(
            (moved.width(), moved.height()),
            (first.width(), first.height())
        );
        move_to(-50, 100, 500, 400);
        assert_eq!(stacking.windowed_area().unwrap().area.left, 0);

        // Borderless over the whole display: the display's corner again.
        // SAFETY: Changes the style of the test's own window.
        unsafe { SetWindowLongW(game, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as i32) };
        move_to(0, 0, screen.0, screen.1);
        assert_eq!(stacking.windowed_area(), None);

        // The desktop app picks the largest window, or the one that covers a display.
        let main = || windows_of_process(std::process::id()).main.unwrap().window;
        let small = window(WS_POPUP, 0, 0, 200, 200);
        assert_eq!(main(), game.0 as isize);
        move_to(0, 0, 150, 150);
        assert_eq!(main(), small.0 as isize);
        let found = windows_of_process(std::process::id());
        assert!(found.fullscreen_monitors.is_empty() && found.monitors().len() == 1);
    }

    /// Real windows, on a desktop of their own that nobody sees.
    #[test]
    fn other_windows_cover_the_overlay_above_a_game() {
        let window = |ex: WINDOW_EX_STYLE| {
            // SAFETY: A plain window of a system class.
            unsafe {
                CreateWindowExW(
                    ex,
                    w!("STATIC"),
                    None,
                    WS_POPUP | WS_VISIBLE,
                    0,
                    0,
                    9,
                    9,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap()
        };
        own_desktop(w!("MillivoltStackingTest"));
        let plain = WINDOW_EX_STYLE(0);
        let (game, a, b) = (window(plain), window(plain), window(plain));
        let topmost_app = window(WS_EX_TOPMOST);
        let overlay = window(crate::window::OVERLAY_EX_STYLE);
        let order = || {
            let mut order = Vec::new();
            // SAFETY: Walks the window order of the test's own desktop.
            let mut next =
                unsafe { GetWindow(game, windows::Win32::UI::WindowsAndMessaging::GW_HWNDFIRST) };
            while let Ok(hwnd) = next {
                if [game, a, b, topmost_app, overlay].contains(&hwnd) {
                    order.push(hwnd);
                }
                next = unsafe {
                    GetWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::GW_HWNDNEXT)
                };
            }
            order
        };

        assert_eq!(order(), [overlay, topmost_app, b, a, game]);
        put_above(overlay, game, insert_after).unwrap();
        assert_eq!(order(), [topmost_app, b, a, overlay, game]);
        assert!(!is_topmost(overlay));
        // Other windows come and go above both.
        insert_after(a, HWND_TOP).unwrap();
        assert_eq!(order(), [topmost_app, a, b, overlay, game]);
        put_above(overlay, game, insert_after).unwrap();
        assert_eq!(order(), [topmost_app, a, b, overlay, game]);
        // Back in the game, which Windows raises.
        insert_after(game, HWND_TOP).unwrap();
        insert_after(overlay, HWND_TOPMOST).unwrap();
        assert_eq!(order(), [overlay, topmost_app, game, a, b]);
        // The game is the first normal window, such as when the Start menu has the focus.
        put_above(overlay, game, insert_after).unwrap();
        assert_eq!(order(), [topmost_app, overlay, game, a, b]);
        assert!(!is_topmost(overlay));
        insert_after(b, HWND_TOP).unwrap();
        assert_eq!(order(), [topmost_app, b, overlay, game, a]);
        insert_after(game, HWND_TOP).unwrap();
        put_above(overlay, game, insert_after).unwrap();
        assert_eq!(order(), [topmost_app, overlay, game, b, a]);
        assert!(!is_topmost(overlay));
        // A game that is topmost itself covers normal windows, and so does the overlay.
        insert_after(game, HWND_TOPMOST).unwrap();
        put_above(overlay, game, insert_after).unwrap();
        insert_after(topmost_app, HWND_TOPMOST).unwrap();
        assert_eq!(order(), [topmost_app, overlay, game, b, a]);

        // A game that runs as administrator: Windows refuses a place below its helper window.
        insert_after(game, HWND_NOTOPMOST).unwrap();
        insert_after(a, HWND_TOP).unwrap();
        insert_after(b, HWND_TOP).unwrap();
        insert_after(overlay, HWND_TOPMOST).unwrap();
        assert_eq!(order(), [overlay, topmost_app, b, a, game]);
        let refuses = |refused: &'static [usize]| {
            let windows = [a, b];
            move |overlay, after| {
                if refused.iter().any(|i| windows[*i] == after) {
                    return Err(windows::Win32::Foundation::E_ACCESSDENIED.into());
                }
                insert_after(overlay, after)
            }
        };
        for _ in 0..2 {
            put_above(overlay, game, refuses(&[0])).unwrap();
            assert_eq!(order(), [topmost_app, b, overlay, a, game]);
            assert!(!is_topmost(overlay));
        }
        // Every window above it is refused.
        insert_after(overlay, HWND_TOPMOST).unwrap();
        put_above(overlay, game, refuses(&[0, 1])).unwrap();
        assert_eq!(order(), [topmost_app, overlay, b, a, game]);
        assert!(!is_topmost(overlay));
    }

    #[test]
    fn overlay_rises_above_a_game_that_moves_to_topmost() {
        own_desktop(w!("MillivoltTopmostRiseTest"));
        let window = |ex: WINDOW_EX_STYLE| {
            // SAFETY: Plain window of a system class on a private desktop.
            unsafe {
                CreateWindowExW(
                    ex,
                    w!("STATIC"),
                    None,
                    WS_POPUP | WS_VISIBLE,
                    0,
                    0,
                    200,
                    200,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap()
        };
        let game = window(WINDOW_EX_STYLE(0));
        let overlay = window(crate::window::OVERLAY_EX_STYLE);

        let mut stacking = Stacking::default();
        stacking.set_game(Some(game.0 as isize));
        stacking.update(overlay);
        assert!(!window_above(overlay, game));

        // Simulate a game going fullscreen/topmost above the overlay without focus changing.
        insert_after(game, HWND_TOPMOST).unwrap();
        assert!(window_above(overlay, game));
        stacking.update(overlay);
        assert!(!window_above(overlay, game));

        // SAFETY: Destroying windows created in this test.
        unsafe {
            let _ = DestroyWindow(overlay);
            let _ = DestroyWindow(game);
        }
    }

    #[test]
    fn game_gone_returns_to_hub_game_when_it_reappears() {
        own_desktop(w!("MillivoltHubGameReturnTest"));
        let window = |x: i32| {
            // SAFETY: Plain window of a system class on a private desktop.
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    None,
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    x,
                    0,
                    300,
                    300,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap()
        };
        let primary = window(0);
        let secondary = window(320);

        let mut stacking = Stacking::default();
        stacking.set_game(Some(primary.0 as isize));
        assert!(!stacking.game_gone());
        assert_eq!(stacking.game, Some(primary.0 as isize));

        // Hide the primary window briefly: stacking follows the secondary window.
        // SAFETY: Hiding a window created in this test.
        unsafe {
            let _ = ShowWindow(primary, SW_SHOWMINNOACTIVE);
        }
        assert!(!stacking.game_gone());
        assert_eq!(stacking.game, Some(secondary.0 as isize));

        // When the primary window returns to view, stacking returns to it without needing
        // the desktop app to resend the game window handle.
        // SAFETY: Restoring a window created in this test.
        unsafe {
            let _ = ShowWindow(primary, SW_SHOWNOACTIVATE);
        }
        assert!(!stacking.game_gone());
        assert_eq!(stacking.game, Some(primary.0 as isize));

        // SAFETY: Destroying windows created in this test.
        unsafe {
            let _ = DestroyWindow(secondary);
            let _ = DestroyWindow(primary);
        }
    }
}
