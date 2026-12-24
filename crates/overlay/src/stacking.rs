//! Where the overlay stands among the other windows.
//!
//! In **In games** mode it belongs to the game: on top of everything while the game has the
//! focus, and just above the game's window while another window has it, so that window covers
//! the overlay as it covers the game. Windows keeps the order from there: windows that are
//! clicked or opened go above both. Only the overlay's own window is ever moved.
//!
//! Windows tells other processes about focus changes only through event hooks, which Millivolt
//! doesn't use, so the overlay looks at the focused window each time it wakes.

use tracing::warn;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_EXSTYLE, GetForegroundWindow, GetWindow, GetWindowLongW,
    GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
};

/// Longest wait before the next look at the focused window while the game has the focus.
const PLAYING_CHECK_MS: u32 = 50;
/// The same while another window has it. Windows puts the game above the overlay when the player
/// returns, so the overlay has to follow at once.
const AWAY_CHECK_MS: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// Above every window.
    Top,
    /// Right above the game's window.
    AboveGame,
}

/// Keeps the overlay's window where it belongs.
#[derive(Debug, Default)]
pub struct Stacking {
    game: Option<isize>,
    /// The focused window and the place chosen for it.
    last: Option<(isize, Place)>,
}

impl Stacking {
    /// The game's window to stay with, or `None` to stay above every window.
    pub fn set_game(&mut self, game: Option<isize>) {
        if self.game != game {
            self.game = game;
            self.last = None;
        }
    }

    /// How long the overlay may sleep before the next [`Stacking::update`], or `None` for as
    /// long as it likes.
    pub fn longest_wait_ms(&self) -> Option<u32> {
        self.game.map(|_| match self.last {
            Some((_, Place::AboveGame)) => AWAY_CHECK_MS,
            _ => PLAYING_CHECK_MS,
        })
    }

    /// Forget the last place, because the window was hidden.
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Move the overlay if it isn't where it belongs. Above every window it is moved only when
    /// the focus changes. Next to the game its place is checked each time, because Windows
    /// reports the new focus a moment before it brings that window forward.
    pub fn update(&mut self, overlay: HWND) {
        // SAFETY: `GetForegroundWindow` has no preconditions.
        let focused = unsafe { GetForegroundWindow() };
        let id = focused.0 as isize;
        let changed = self.last.is_none_or(|(last, _)| last != id);
        if !changed && self.last.is_some_and(|(_, place)| place == Place::Top) {
            return;
        }
        let place = match self.game.map(|g| HWND(g as *mut core::ffi::c_void)) {
            Some(game) => {
                // No window has the focus in the middle of a switch: wait for the next one.
                if focused.is_invalid() && self.last.is_some() {
                    return;
                }
                place(
                    process_of(focused),
                    process_of(game),
                    // SAFETY: Both calls accept any handle and only read.
                    unsafe {
                        MonitorFromWindow(overlay, MONITOR_DEFAULTTONEAREST)
                            == MonitorFromWindow(game, MONITOR_DEFAULTTONEAREST)
                    },
                )
            }
            None => Place::Top,
        };
        let moved = match (place, self.game) {
            (Place::AboveGame, Some(game)) => {
                put_above(overlay, HWND(game as *mut core::ffi::c_void), insert_after)
            }
            _ => insert_after(overlay, HWND_TOPMOST),
        };
        if let Err(error) = moved
            && changed
        {
            warn!(%error, ?place, "could not change the overlay's place in the window order");
        }
        self.last = Some((id, place));
    }
}

/// `focused` and `game` are process IDs, 0 for a window that is gone. An overlay on another
/// display than the game has no game under it and stays on top.
fn place(focused: u32, game: u32, same_display: bool) -> Place {
    if game == 0 || focused == game || !same_display {
        Place::Top
    } else {
        Place::AboveGame
    }
}

fn process_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: Reads the window's process ID; a stale or null handle leaves `pid` at 0.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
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
        CreateWindowExW, HWND_TOP, WINDOW_EX_STYLE, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::w;

    #[test]
    fn the_overlay_stays_with_the_game() {
        assert_eq!(place(7, 7, true), Place::Top);
        assert_eq!(place(8, 7, true), Place::AboveGame);
        assert_eq!(place(8, 7, false), Place::Top);
        assert_eq!(place(8, 0, true), Place::Top);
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
        // SAFETY: Runs before this thread has any window; the desktop goes with the process.
        unsafe {
            let desktop = CreateDesktopW(
                w!("MillivoltStackingTest"),
                None,
                None,
                DESKTOP_CONTROL_FLAGS(0),
                0x1000_0000, // GENERIC_ALL
                None,
            )
            .unwrap();
            SetThreadDesktop(desktop).unwrap();
        }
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
}
