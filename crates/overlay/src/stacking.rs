//! Where the overlay stands among the other windows.
//!
//! In **In games** mode it belongs to the game: on top of everything while the game has the
//! focus, and right above the game's window while another window has it, so that window covers
//! the overlay as it covers the game. Windows keeps the order from there: windows that are
//! clicked or opened go above both. Only the overlay's own window is ever moved.
//!
//! Windows tells other processes about focus changes only through event hooks, which Millivolt
//! doesn't use, so the overlay looks at the focused window each time it wakes.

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

    /// Move the overlay if the focus changed since the last call.
    pub fn update(&mut self, overlay: HWND) {
        // SAFETY: `GetForegroundWindow` has no preconditions.
        let focused = unsafe { GetForegroundWindow() };
        let id = focused.0 as isize;
        if self.last.is_some_and(|(last, _)| last == id) {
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
        match (place, self.game) {
            (Place::AboveGame, Some(game)) => {
                put_above(overlay, HWND(game as *mut core::ffi::c_void));
            }
            _ => insert_after(overlay, HWND_TOPMOST),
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

/// Puts `overlay` right above `game`, without touching the game's window.
fn put_above(overlay: HWND, game: HWND) {
    // SAFETY: Reads the window order; there is none above the first window.
    let above = unsafe { GetWindow(game, GW_HWNDPREV) }.unwrap_or_default();
    if above == overlay {
        return;
    }
    if !above.is_invalid() && is_topmost(above) == is_topmost(game) {
        insert_after(overlay, above);
        return;
    }
    // The game is the first of its kind, topmost or normal, so the overlay becomes the first.
    insert_after(overlay, HWND_TOPMOST);
    if !is_topmost(game) {
        // Moves only a window that is topmost, to the first place below those.
        insert_after(overlay, HWND_NOTOPMOST);
    }
}

fn insert_after(overlay: HWND, after: HWND) {
    // SAFETY: Moves only our own window in the order; the flags keep its place, size and focus.
    unsafe {
        let _ = SetWindowPos(
            overlay,
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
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
        put_above(overlay, game);
        assert_eq!(order(), [topmost_app, b, a, overlay, game]);
        assert!(!is_topmost(overlay));
        // Other windows come and go above both.
        insert_after(a, HWND_TOP);
        assert_eq!(order(), [topmost_app, a, b, overlay, game]);
        put_above(overlay, game);
        assert_eq!(order(), [topmost_app, a, b, overlay, game]);
        // Back in the game, which Windows raises.
        insert_after(game, HWND_TOP);
        insert_after(overlay, HWND_TOPMOST);
        assert_eq!(order(), [overlay, topmost_app, game, a, b]);
        // The game is the first normal window, such as when the Start menu has the focus.
        put_above(overlay, game);
        assert_eq!(order(), [topmost_app, overlay, game, a, b]);
        assert!(!is_topmost(overlay));
        insert_after(b, HWND_TOP);
        assert_eq!(order(), [topmost_app, b, overlay, game, a]);
        insert_after(game, HWND_TOP);
        put_above(overlay, game);
        assert_eq!(order(), [topmost_app, overlay, game, b, a]);
        assert!(!is_topmost(overlay));
        // A game that is topmost itself covers normal windows, and so does the overlay.
        insert_after(game, HWND_TOPMOST);
        put_above(overlay, game);
        insert_after(topmost_app, HWND_TOPMOST);
        assert_eq!(order(), [topmost_app, overlay, game, b, a]);
    }
}
