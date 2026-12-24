//! The focused app while the hub finds out whether it is a game.

use millivolt_shared::FrameSample;

use crate::game_watcher::WatchedGame;

/// How long an app must draw without a pause to count as a game. Longer than most animations of
/// ordinary apps.
const STEADY_MS: f64 = 300.0;

/// The same while another game is tracked, which must not lose its place too easily.
const STEADY_TO_REPLACE_MS: f64 = 600.0;

/// A longer time between two frames is a pause (10 FPS).
const PAUSE_MS: f64 = 100.0;

/// How long a newly focused app is looked at closely, and how long after frames in quick
/// succession. A game that takes longer to show its first frames is looked at closely again once
/// it does; an app that draws now and then, such as a blinking cursor, isn't.
const CLOSE_LOOK_MS: u64 = 3_000;
const CLOSE_LOOK_AFTER_FRAMES_MS: u64 = 500;

/// Most frames kept: the overlay's graph shows no more than this many.
const MOST_FRAMES: usize = crate::ring_buffer::DEFAULT_RING_CAPACITY;

#[derive(Debug)]
pub(crate) struct Candidate {
    pub game: WatchedGame,
    /// Consecutive telemetry readings in which it had a frame rate.
    pub hits: u32,
    since_ms: u64,
    /// Its frames so far, which become the start of the graph.
    pub frames: Vec<FrameSample>,
    /// Present times of the first and the newest frame since the last pause.
    steady: Option<(f64, f64)>,
    /// Looks that brought frames since the last pause.
    looks: u32,
    last_frames_ms: Option<u64>,
}

impl Candidate {
    pub fn new(game: WatchedGame, now_ms: u64) -> Self {
        Self {
            game,
            hits: 0,
            since_ms: now_ms,
            frames: Vec::new(),
            steady: None,
            looks: 0,
            last_frames_ms: None,
        }
    }

    /// Add the frames that one look brought, oldest first.
    pub fn add(&mut self, frames: Vec<FrameSample>, now_ms: u64) {
        let (Some(first), Some(last)) = (frames.first(), frames.last()) else {
            return;
        };
        let continues = |from: f64, to: f64| (0.0..=PAUSE_MS).contains(&(to - from));
        let mut steady = self.steady.filter(|s| continues(s.1, first.t_ms));
        if steady.is_none() {
            self.looks = 0;
        }
        for frame in &frames {
            steady = match steady {
                Some((from, newest)) if continues(newest, frame.t_ms) => Some((from, frame.t_ms)),
                _ => Some((frame.t_ms, frame.t_ms)),
            };
        }
        debug_assert!(steady.is_some_and(|s| s.1 == last.t_ms));
        self.steady = steady;
        self.looks += 1;
        self.last_frames_ms = Some(now_ms);
        self.frames.extend(frames);
        let excess = self.frames.len().saturating_sub(MOST_FRAMES);
        self.frames.drain(..excess);
    }

    /// How long it has drawn without a pause. Frames from a single look don't count: they may be
    /// left from long ago.
    fn steady_ms(&self) -> f64 {
        self.steady
            .filter(|_| self.looks >= 2)
            .map_or(0.0, |(from, newest)| newest - from)
    }

    pub fn is_game(&self, replaces_another: bool) -> bool {
        self.steady_ms()
            >= if replaces_another {
                STEADY_TO_REPLACE_MS
            } else {
                STEADY_MS
            }
    }

    /// Whether it is halfway to being a game.
    pub fn is_likely(&self) -> bool {
        self.steady_ms() >= STEADY_MS * 0.5
    }

    /// Whether another look soon may settle it.
    pub fn worth_a_close_look(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.since_ms) < CLOSE_LOOK_MS
            || (self.steady.is_some_and(|(from, newest)| newest > from)
                && self
                    .last_frames_ms
                    .is_some_and(|at| now_ms.saturating_sub(at) < CLOSE_LOOK_AFTER_FRAMES_MS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Looks 50 ms apart at an app that draws a frame every `ms` from `from` to `to`.
    fn watch(ms: f64, from: f64, to: f64) -> (Candidate, Option<u64>) {
        let game = WatchedGame {
            pid: 7,
            exe_name: "game.exe".into(),
        };
        let (mut app, mut found, mut next) = (Candidate::new(game, 0), None, from);
        for now in (0..2_000_u64).step_by(50) {
            let mut frames = Vec::new();
            while next <= now as f64 && next <= to {
                frames.push(FrameSample {
                    t_ms: 90_000.0 + next,
                    frametime_ms: ms as f32,
                });
                next += ms;
            }
            app.add(frames, now);
            if app.is_game(false) && found.is_none() {
                found = Some(now);
            }
        }
        (app, found)
    }

    #[test]
    fn a_game_is_found_soon_after_its_first_frame() {
        for ms in [2.0, 8.3, 16.7, 33.3] {
            let (_, found) = watch(ms, 100.0, 9_000.0);
            assert!(found.is_some_and(|at| at <= 450), "{ms} ms: {found:?}");
        }
    }

    #[test]
    fn a_short_animation_or_a_blinking_cursor_is_not_a_game() {
        assert_eq!(watch(8.3, 100.0, 350.0).1, None);
        assert_eq!(watch(500.0, 0.0, 9_000.0).1, None);
        assert_eq!(watch(8.3, 0.0, -1.0).1, None, "no frames");
    }

    #[test]
    fn frames_left_from_earlier_are_not_enough() {
        let (mut app, _) = watch(8.3, 0.0, -1.0);
        let old = |from: u32| {
            (from..from + 100)
                .map(|i| FrameSample {
                    t_ms: f64::from(i) * 8.0,
                    frametime_ms: 8.0,
                })
                .collect()
        };
        app.add(old(0), 2_000);
        assert!(!app.is_game(false) && !app.is_likely());
        app.add(old(5_000), 2_050);
        assert!(!app.is_game(false), "a pause in between");
        app.add(old(5_100), 2_100);
        assert!(app.is_game(false) && app.is_game(true));
    }

    #[test]
    fn close_looks_end_when_nothing_happens() {
        let (mut app, _) = watch(8.3, 0.0, -1.0);
        assert!(app.worth_a_close_look(2_900) && !app.worth_a_close_look(3_000));
        let frame = |t_ms| FrameSample {
            t_ms,
            frametime_ms: 8.0,
        };
        app.add(vec![frame(1.0)], 10_000);
        assert!(!app.worth_a_close_look(10_000), "a single frame");
        app.add(vec![frame(9_001.0), frame(9_009.0)], 20_000);
        assert!(app.worth_a_close_look(20_400) && !app.worth_a_close_look(20_500));
    }
}
