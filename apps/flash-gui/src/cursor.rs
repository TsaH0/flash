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
    last_tick: Instant,
}

/// Critically damped spring tuned for ~45 ms crisp glide with zero overshoot.
const STIFFNESS: f32 = 580.0;
const DAMPING: f32 = 48.2; // ~ 2 * sqrt(STIFFNESS)
const SETTLE_POS_EPS: f32 = 0.25;
const SETTLE_VEL_EPS: f32 = 1.0;

impl SmoothCursor {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            initialized: false,
            cur: [0.0; 4],
            vel: [0.0; 4],
            target: [0.0; 4],
            last_tick: Instant::now(),
        }
    }

    pub fn set_target(&mut self, rect: [f32; 4]) {
        self.set_target_at(rect, Instant::now());
    }

    fn set_target_at(&mut self, rect: [f32; 4], now: Instant) {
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

        // Semi-implicit Euler in small substeps for unconditional stability.
        let substeps = 2;
        let h = dt / substeps as f32;
        for _ in 0..substeps {
            for i in 0..4 {
                let disp = self.cur[i] - self.target[i];
                let acc = -STIFFNESS * disp - DAMPING * self.vel[i];
                self.vel[i] += acc * h;
                self.cur[i] += self.vel[i] * h;
            }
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

    #[test]
    fn a_glide_after_rest_starts_when_the_target_moves() {
        let t0 = Instant::now();
        let mut c = SmoothCursor::new(true);
        c.set_target_at([0.0, 0.0, 8.0, 16.0], t0);
        assert!(!c.step(t0));
        // A second at rest, then a move: the first frame 8 ms later moves
        // the cursor as an 8 ms step does, not as a clamped 50 ms one.
        let moved = t0 + Duration::from_secs(1);
        c.set_target_at([100.0, 0.0, 8.0, 16.0], moved);
        assert!(c.step(moved + Duration::from_millis(8)));
        let x = c.rect()[0];
        assert!(x > 0.0 && x < 5.0, "{x}");
    }

    #[test]
    fn it_settles_exactly_on_the_target() {
        let t0 = Instant::now();
        let mut c = SmoothCursor::new(true);
        c.set_target_at([0.0; 4], t0);
        c.set_target_at([40.0, 20.0, 8.0, 16.0], t0);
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
        c.set_target([0.0; 4]);
        c.set_target([40.0, 20.0, 8.0, 16.0]);
        assert!(!c.step(Instant::now()));
        assert_eq!(c.rect(), [40.0, 20.0, 8.0, 16.0]);
    }
}
