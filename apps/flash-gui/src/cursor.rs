//! Neovide-style critically damped spring cursor animation.
//!
//! Input is applied immediately in the editor; the visual cursor smoothly glides
//! toward the target rect and settles to 0% CPU/GPU usage when stationary.

use std::time::Instant;

/// Animated cursor rectangle in physical pixels.
#[derive(Debug, Clone)]
pub struct SmoothCursor {
    enabled: bool,
    initialized: bool,
    cur: [f32; 4],    // x, y, w, h
    vel: [f32; 4],    // vx, vy, vw, vh
    target: [f32; 4], // tx, ty, tw, th
    /// The spring's natural frequency for the current glide (rad/s).
    omega: f32,
    last_tick: Instant,
}

/// A critically damped spring (no overshoot) per coordinate. From rest,
/// a gap of `d` pixels is within 0.25 px after about `ln(4d)·1.3/ω`
/// seconds.
///
/// A short move (typing, a shape change on entering insert mode): about
/// 40 ms for a cell, so the cursor keeps up with the text (as Neovide's
/// `cursor_short_animation_length`).
const OMEGA_SHORT: f32 = 140.0;
/// Any other move: a glide the eye can follow, about 130 ms for a few
/// cells.
const OMEGA_LONG: f32 = 42.0;
/// A move is short when it stays on its row and covers at most this many
/// cells.
const SHORT_MOVE_CELLS: f32 = 2.0;
const SETTLE_POS_EPS: f32 = 0.25;
/// At rest: within a quarter pixel, moving under 0.1 px a frame at 120 Hz.
const SETTLE_VEL_EPS: f32 = 10.0;

impl SmoothCursor {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            initialized: false,
            cur: [0.0; 4],
            vel: [0.0; 4],
            target: [0.0; 4],
            omega: OMEGA_LONG,
            last_tick: Instant::now(),
        }
    }

    /// Enables or disables smooth spring animation at runtime (`gui-cursor-animation`).
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled && self.initialized {
            self.cur = self.target;
            self.vel = [0.0; 4];
        }
    }

    /// Moves the target to `rect`; `cell` is the cell size, which tells a
    /// short move from a jump.
    #[allow(dead_code)]
    pub fn set_target(&mut self, rect: [f32; 4], cell: (f32, f32)) {
        self.set_target_at(rect, cell, Instant::now());
    }

    /// Moves the target to `rect` at timestamp `now` so the first animation
    /// step uses the same clock reading as [`SmoothCursor::step`].
    pub fn set_target_at(&mut self, rect: [f32; 4], (cw, ch): (f32, f32), now: Instant) {
        if self.initialized && rect != self.target {
            // Measured from the last target, not the drawn cursor: while
            // typing fast the cursor may trail, but each key is one cell.
            let dx = (rect[0] - self.target[0]).abs();
            let dy = (rect[1] - self.target[1]).abs();
            let short = dy < ch * 0.5 && dx <= cw * SHORT_MOVE_CELLS + 0.5;
            self.omega = if short { OMEGA_SHORT } else { OMEGA_LONG };
        }
        if !self.enabled || !self.initialized {
            self.cur = rect;
            self.vel = [0.0; 4];
            self.initialized = true;
            self.last_tick = now;
        } else if rect != self.target && !self.is_animating() {
            // At rest since the last frame: the glide starts now, not at
            // that frame (its time would be one long first step).
            self.last_tick = now;
        }
        self.target = rect;
    }

    /// Advances the spring physics to `now`. Returns whether the cursor is still
    /// moving and needs another frame.
    pub fn step(&mut self, now: Instant) -> bool {
        if !self.enabled || !self.initialized {
            self.cur = self.target;
            self.vel = [0.0; 4];
            self.last_tick = now;
            return false;
        }
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .clamp(0.0, 0.05);
        self.last_tick = now;
        if dt <= 0.0 {
            return self.is_animating();
        }

        // The critically damped spring solved exactly over `dt` (the
        // target holds still within a step): stable for any `dt` and
        // stiffness, unlike a numerical step.
        let w = self.omega;
        let decay = (-w * dt).exp();
        for i in 0..4 {
            let d = self.cur[i] - self.target[i];
            let v = self.vel[i];
            let c = v + w * d;
            self.cur[i] = self.target[i] + (d + c * dt) * decay;
            self.vel[i] = (v - w * c * dt) * decay;
        }

        if !self.is_animating() {
            self.cur = self.target;
            self.vel = [0.0; 4];
            false
        } else {
            true
        }
    }

    pub fn is_animating(&self) -> bool {
        if !self.enabled || !self.initialized {
            return false;
        }
        (0..4).any(|i| {
            (self.cur[i] - self.target[i]).abs() > SETTLE_POS_EPS
                || self.vel[i].abs() > SETTLE_VEL_EPS
        })
    }

    pub fn rect(&self) -> [f32; 4] {
        self.cur
    }

    pub fn reset(&mut self) {
        self.initialized = false;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::SmoothCursor;

    const CELL: (f32, f32) = (8.0, 16.0);

    /// Steps at 8 ms (a 120 Hz display) until the cursor rests; how long
    /// that took.
    fn settle_time(c: &mut SmoothCursor, from: Instant) -> Duration {
        let mut t = from;
        while c.step(t) {
            t += Duration::from_millis(8);
            assert!(t - from < Duration::from_secs(2), "never settles");
        }
        t - from
    }

    /// One typed character: the cursor is on it within ~50 ms.
    #[test]
    fn a_typed_character_settles_quickly() {
        let t0 = Instant::now();
        let mut c = SmoothCursor::new(true);
        c.set_target_at([80.0, 32.0, 2.0, 14.0], CELL, t0);
        c.step(t0);
        let t1 = t0 + Duration::from_secs(1);
        c.set_target_at([88.0, 32.0, 2.0, 14.0], CELL, t1);
        let took = settle_time(&mut c, t1);
        assert!(took <= Duration::from_millis(56), "{took:?}");
        assert_eq!(c.rect(), [88.0, 32.0, 2.0, 14.0]);
    }

    /// Typing faster than a glide: each key is a short move (from the last
    /// target), so the cursor never falls into the slow glide.
    #[test]
    fn fast_typing_keeps_the_short_glide() {
        let t0 = Instant::now();
        let mut c = SmoothCursor::new(true);
        c.set_target_at([0.0, 0.0, 2.0, 14.0], CELL, t0);
        c.step(t0);
        let mut t = t0;
        for i in 1..=10 {
            t += Duration::from_millis(16);
            c.set_target_at([8.0 * i as f32, 0.0, 2.0, 14.0], CELL, t);
            c.step(t);
        }
        let gap = 80.0 - c.rect()[0];
        assert!(gap < 8.0, "within a cell of the text: {gap}");
    }

    /// A jump still glides (not a snap), and settles without overshoot.
    #[test]
    fn a_jump_glides_without_overshoot() {
        let t0 = Instant::now();
        let mut c = SmoothCursor::new(true);
        c.set_target_at([0.0, 0.0, 8.0, 16.0], CELL, t0);
        c.step(t0);
        c.set_target_at([400.0, 320.0, 8.0, 16.0], CELL, t0);
        let mut t = t0;
        let mut seen_mid = false;
        while c.step(t) {
            let [x, y, ..] = c.rect();
            assert!(x <= 400.0 && y <= 320.0, "overshoot: {x}, {y}");
            seen_mid |= x > 10.0 && x < 390.0;
            t += Duration::from_millis(8);
        }
        assert!(seen_mid, "it glided");
        assert!(t - t0 <= Duration::from_millis(400), "{:?}", t - t0);
    }

    /// A long frame (a stall clamped to 50 ms) neither explodes nor
    /// overshoots, even with the stiff spring.
    #[test]
    fn a_long_frame_is_stable() {
        let t0 = Instant::now();
        let mut c = SmoothCursor::new(true);
        c.set_target_at([0.0, 0.0, 8.0, 16.0], CELL, t0);
        c.step(t0);
        let t1 = t0 + Duration::from_secs(1);
        c.set_target_at([16.0, 0.0, 8.0, 16.0], CELL, t1);
        c.step(t1 + Duration::from_millis(200));
        let x = c.rect()[0];
        assert!((0.0..=16.0).contains(&x), "{x}");
    }

    #[test]
    fn a_glide_after_rest_starts_when_the_target_moves() {
        let t0 = Instant::now();
        let mut c = SmoothCursor::new(true);
        c.set_target_at([0.0, 0.0, 8.0, 16.0], CELL, t0);
        assert!(!c.step(t0));
        // A second at rest, then a move: the first frame 8 ms later moves
        // the cursor as an 8 ms step does, not as a clamped 50 ms one.
        let moved = t0 + Duration::from_secs(1);
        c.set_target_at([100.0, 0.0, 8.0, 16.0], CELL, moved);
        assert!(c.step(moved + Duration::from_millis(8)));
        let x = c.rect()[0];
        assert!(x > 0.0 && x < 5.0, "{x}");
    }

    #[test]
    fn it_settles_exactly_on_the_target() {
        let t0 = Instant::now();
        let mut c = SmoothCursor::new(true);
        c.set_target_at([0.0; 4], CELL, t0);
        c.set_target_at([40.0, 20.0, 8.0, 16.0], CELL, t0);
        let mut t = t0;
        for _ in 0..200 {
            t += Duration::from_millis(8);
            if !c.step(t) {
                break;
            }
        }
        assert!(!c.is_animating());
        assert_eq!(c.rect(), [40.0, 20.0, 8.0, 16.0]);
    }

    #[test]
    fn disabled_jumps() {
        let mut c = SmoothCursor::new(false);
        c.set_target([0.0; 4], CELL);
        c.set_target([40.0, 20.0, 8.0, 16.0], CELL);
        assert!(!c.step(Instant::now()));
        assert_eq!(c.rect(), [40.0, 20.0, 8.0, 16.0]);
    }
}
