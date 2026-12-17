//! The animated text cursor: a tail of four spring-driven corners that
//! stretches from where the cursor was to where it is.
//!
//! The cursor itself is drawn on its cell at once, so input never waits for
//! the animation. Behind it, each corner of the old rectangle flies to the
//! same corner of the new one: the corners facing the move are there at
//! once, the ones behind follow, and the shape between them is the trail
//! (as in kitty, Neovide and Zed). At rest nothing is drawn or computed.

use std::time::Instant;

/// A quadrilateral in physical pixels: top left, top right, bottom right,
/// bottom left.
pub type Corners = [[f32; 2]; 4];

/// A critically damped spring (no overshoot) pulling one corner home.
#[derive(Debug, Clone, Copy, Default)]
struct Spring {
    /// From the corner's place on the target to where it is drawn.
    offset: [f32; 2],
    vel: [f32; 2],
    /// Natural frequency for the current move (rad/s).
    omega: f32,
}

/// Animated cursor rectangle in physical pixels.
#[derive(Debug, Clone)]
pub struct SmoothCursor {
    enabled: bool,
    initialized: bool,
    target: [f32; 4], // x, y, w, h
    springs: [Spring; 4],
    last_tick: Instant,
}

/// From rest, a corner `d` pixels away is within 0.25 px after about
/// `ln(4d)·1.3/ω` seconds.
///
/// The stiffest, for corners that nearly face the move. One that does is
/// there at once: the tail never comes loose from the cursor.
const OMEGA_LEAD: f32 = 200.0;
/// The corners behind, on a short move (typing): about 50 ms for a cell.
const OMEGA_TAIL_SHORT: f32 = 120.0;
/// The corners behind, on any other move: about 200 ms across a page.
const OMEGA_TAIL_LONG: f32 = 32.0;
/// A move is short when it stays on its row and covers at most this many
/// cells.
const SHORT_MOVE_CELLS: f32 = 2.0;
const SETTLE_POS_EPS: f32 = 0.25;
/// At rest: within a quarter pixel, moving under 0.1 px a frame at 120 Hz.
const SETTLE_VEL_EPS: f32 = 10.0;

impl Spring {
    fn at_rest(&self) -> bool {
        self.offset.iter().all(|o| o.abs() <= SETTLE_POS_EPS)
            && self.vel.iter().all(|v| v.abs() <= SETTLE_VEL_EPS)
    }

    /// The spring solved exactly over `dt` (the target holds still within
    /// a step): stable for any `dt` and stiffness, unlike a numerical step.
    fn step(&mut self, dt: f32) {
        let w = self.omega;
        let decay = (-w * dt).exp();
        for (d, v) in self.offset.iter_mut().zip(&mut self.vel) {
            let c = *v + w * *d;
            *d = (*d + c * dt) * decay;
            *v = (*v - w * c * dt) * decay;
        }
    }
}

fn corners([x, y, w, h]: [f32; 4]) -> Corners {
    [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
}

impl SmoothCursor {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            initialized: false,
            target: [0.0; 4],
            springs: [Spring::default(); 4],
            last_tick: Instant::now(),
        }
    }

    /// Enables or disables the animation at runtime (`gui-cursor-animation`).
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.springs = [Spring::default(); 4];
        }
    }

    /// Moves the cursor to `rect` at `now`, the clock reading the next
    /// [`SmoothCursor::step`] gets; `cell` is the cell size, which tells a
    /// short move from a jump.
    pub fn set_target_at(&mut self, rect: [f32; 4], (cw, ch): (f32, f32), now: Instant) {
        if !self.enabled || !self.initialized {
            self.target = rect;
            self.springs = [Spring::default(); 4];
            self.initialized = true;
            self.last_tick = now;
            return;
        }
        if rect == self.target {
            return;
        }
        if !self.is_animating() {
            // At rest since the last frame: the move starts now, not at
            // that frame (its time would be one long first step).
            self.last_tick = now;
        }
        // Measured from the last target, not the drawn tail: while typing
        // fast the tail may lag, but each key is one cell.
        let dx = (rect[0] - self.target[0]).abs();
        let dy = (rect[1] - self.target[1]).abs();
        let short = dy < ch * 0.5 && dx <= cw * SHORT_MOVE_CELLS + 0.5;
        let tail = if short {
            OMEGA_TAIL_SHORT
        } else {
            OMEGA_TAIL_LONG
        };

        let from = self.corners();
        let to = corners(rect);
        let center = [rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5];
        // How far each corner faces its own way home: 1 leads, -1 trails.
        let facing: [f32; 4] = std::array::from_fn(|i| {
            let way = [to[i][0] - from[i][0], to[i][1] - from[i][1]];
            let out = [to[i][0] - center[0], to[i][1] - center[1]];
            let len = way[0].hypot(way[1]) * out[0].hypot(out[1]);
            if len > 0.0 {
                (way[0] * out[0] + way[1] * out[1]) / len
            } else {
                0.0
            }
        });
        let least = facing.iter().copied().fold(f32::INFINITY, f32::min);
        let most = facing.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        for (i, spring) in self.springs.iter_mut().enumerate() {
            // Only a change of size, in place, has no leading corner.
            let lead = if most - least > 0.01 {
                (facing[i] - least) / (most - least)
            } else {
                0.0
            };
            if lead > 0.99 {
                *spring = Spring::default();
                continue;
            }
            spring.omega = tail + (OMEGA_LEAD - tail) * lead;
            for axis in 0..2 {
                let offset = from[i][axis] - to[i][axis];
                // Keep momentum only toward the new place. Above omega *
                // offset even a critically damped spring would pass it.
                let limit = -spring.omega * offset;
                spring.offset[axis] = offset;
                spring.vel[axis] = spring.vel[axis].clamp(limit.min(0.0), limit.max(0.0));
            }
        }
        self.target = rect;
    }

    /// Advances the springs to `now`. Returns whether the tail is still
    /// moving and needs another frame.
    pub fn step(&mut self, now: Instant) -> bool {
        // A stall plays as one long frame, not as a skipped animation.
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .min(0.05);
        self.last_tick = now;
        if !self.is_animating() {
            return false;
        }
        for spring in &mut self.springs {
            spring.step(dt);
        }
        if self.is_animating() {
            return true;
        }
        self.springs = [Spring::default(); 4];
        false
    }

    pub fn is_animating(&self) -> bool {
        self.springs.iter().any(|s| !s.at_rest())
    }

    /// The stretched shape behind the cursor, while it moves.
    pub fn trail(&self) -> Option<Corners> {
        self.is_animating().then(|| self.corners())
    }

    fn corners(&self) -> Corners {
        let home = corners(self.target);
        std::array::from_fn(|i| {
            let [dx, dy] = self.springs[i].offset;
            [home[i][0] + dx, home[i][1] + dy]
        })
    }

    /// Forgets the position: the next target is taken without a trail.
    pub fn reset(&mut self) {
        self.initialized = false;
        self.springs = [Spring::default(); 4];
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{SmoothCursor, corners};

    const CELL: (f32, f32) = (8.0, 16.0);
    const FRAME: Duration = Duration::from_millis(8);

    fn at(rect: [f32; 4], now: Instant) -> SmoothCursor {
        let mut c = SmoothCursor::new(true);
        c.set_target_at(rect, CELL, now);
        assert!(!c.step(now));
        c
    }

    /// Steps at 8 ms (a 120 Hz display) until the cursor rests; how long
    /// that took.
    fn settle_time(c: &mut SmoothCursor, from: Instant) -> Duration {
        let mut t = from;
        while c.step(t) {
            t += FRAME;
            assert!(t - from < Duration::from_secs(2), "never settles");
        }
        t - from
    }

    /// The corners ahead are on the new cell from the first frame, the ones
    /// behind on their way: the cursor stretches, it is not a rigid box that
    /// slides, and the tail is never loose from it.
    #[test]
    fn a_jump_stretches_the_cursor() {
        let t = Instant::now();
        let mut c = at([0.0, 0.0, 8.0, 16.0], t);
        c.set_target_at([400.0, 0.0, 8.0, 16.0], CELL, t);
        assert_eq!(c.trail(), Some(corners([0.0, 0.0, 408.0, 16.0])));
        assert!(c.step(t + Duration::from_millis(32)));
        let [tl, tr, br, bl] = c.trail().unwrap();
        assert_eq!(tr[0], 408.0);
        assert!(tl[0] < 320.0, "the back has not: {tl:?}");
        assert!((tl[0] - bl[0]).abs() < 0.01 && (tr[0] - br[0]).abs() < 0.01);
        assert_eq!((tl[1], br[1]), (0.0, 16.0), "a level move stays level");
    }

    /// Down and to the right: the bottom right corner leads, the top left
    /// one trails, the other two are between.
    #[test]
    fn a_diagonal_jump_tapers_to_the_far_corner() {
        let t = Instant::now();
        let mut c = at([0.0, 0.0, 16.0, 16.0], t);
        c.set_target_at([400.0, 400.0, 16.0, 16.0], CELL, t);
        c.step(t + Duration::from_millis(24));
        let home = corners([400.0, 400.0, 16.0, 16.0]);
        let now = c.trail().unwrap();
        let left: Vec<f32> = (0..4)
            .map(|i| (home[i][0] - now[i][0]).hypot(home[i][1] - now[i][1]))
            .collect();
        assert!(left[0] > left[1] && left[1] > left[2], "{left:?}");
        assert!((left[1] - left[3]).abs() < 0.1, "{left:?}");
    }

    /// One typed character: the tail is gone within ~50 ms.
    #[test]
    fn a_typed_character_settles_quickly() {
        let t = Instant::now();
        let mut c = at([80.0, 32.0, 2.0, 14.0], t);
        c.set_target_at([88.0, 32.0, 2.0, 14.0], CELL, t);
        assert!(c.step(t), "a typed character has a trail too");
        let took = settle_time(&mut c, t);
        assert!(took <= Duration::from_millis(56), "{took:?}");
        assert_eq!(c.trail(), None);
    }

    /// Each key is a short move (from the last target), so the tail stays
    /// close however fast they come.
    #[test]
    fn fast_typing_keeps_the_tail_short() {
        let t0 = Instant::now();
        let mut c = at([0.0, 0.0, 2.0, 14.0], t0);
        let mut t = t0;
        for i in 1..=10 {
            t += Duration::from_millis(16);
            c.set_target_at([8.0 * i as f32, 0.0, 2.0, 14.0], CELL, t);
            c.step(t);
        }
        let tail = 80.0 - c.trail().unwrap()[0][0];
        assert!(tail <= 20.0, "within a few cells of the text: {tail}");
    }

    #[test]
    fn a_jump_settles_without_overshoot() {
        let t0 = Instant::now();
        let mut c = at([0.0, 0.0, 8.0, 16.0], t0);
        c.set_target_at([400.0, 320.0, 8.0, 16.0], CELL, t0);
        let mut t = t0;
        while c.step(t) {
            for [x, y] in c.trail().unwrap() {
                assert!(x <= 408.01 && y <= 336.01, "overshoot: {x}, {y}");
            }
            t += FRAME;
        }
        assert!(t - t0 <= Duration::from_millis(400), "{:?}", t - t0);
    }

    /// Turning around mid-flight: nothing drifts on in the old direction.
    #[test]
    fn reversing_a_jump_turns_at_once() {
        let t = Instant::now();
        let start = [0.0, 0.0, 8.0, 16.0];
        let mut c = at(start, t);
        c.set_target_at([400.0, 320.0, 8.0, 16.0], CELL, t);
        let turn = t + Duration::from_millis(16);
        c.step(turn);
        let before = c.trail().unwrap();
        c.set_target_at(start, CELL, turn);
        let turned = c.trail().unwrap();
        assert_eq!(turned[0], [0.0, 0.0], "leads now");
        assert_eq!(turned[1..], before[1..], "the others go on from there");
        c.step(turn + FRAME);
        let after = c.trail().unwrap();
        for i in 1..4 {
            assert!(after[i][0] < before[i][0] && after[i][1] < before[i][1]);
        }
    }

    /// A second at rest, then a move: the first frame 8 ms later moves the
    /// tail as an 8 ms step does, not as a clamped 50 ms one.
    #[test]
    fn a_move_after_rest_starts_when_the_target_moves() {
        let t0 = Instant::now();
        let mut c = at([0.0, 0.0, 8.0, 16.0], t0);
        let moved = t0 + Duration::from_secs(1);
        c.set_target_at([100.0, 0.0, 8.0, 16.0], CELL, moved);
        assert!(c.step(moved + FRAME));
        let x = c.trail().unwrap()[0][0];
        assert!(x > 0.0 && x < 5.0, "{x}");
    }

    /// A long frame (a stall clamped to 50 ms) neither explodes nor
    /// overshoots.
    #[test]
    fn a_long_frame_is_stable() {
        let t = Instant::now();
        let mut c = at([0.0, 0.0, 8.0, 16.0], t);
        c.set_target_at([400.0, 0.0, 8.0, 16.0], CELL, t);
        c.step(t + Duration::from_millis(200));
        let x = c.trail().unwrap()[0][0];
        assert!((0.0..=400.0).contains(&x), "{x}");
    }

    #[test]
    fn no_trail_when_disabled_or_after_a_reset() {
        let t = Instant::now();
        let mut c = SmoothCursor::new(false);
        c.set_target_at([0.0, 0.0, 8.0, 16.0], CELL, t);
        c.set_target_at([40.0, 20.0, 8.0, 16.0], CELL, t);
        assert!(!c.step(t) && c.trail().is_none());

        let mut c = at([0.0, 0.0, 8.0, 16.0], t);
        c.set_target_at([40.0, 20.0, 8.0, 16.0], CELL, t);
        c.set_enabled(false);
        assert!(!c.step(t) && c.trail().is_none());

        let mut c = at([0.0, 0.0, 8.0, 16.0], t);
        c.reset();
        c.set_target_at([40.0, 20.0, 8.0, 16.0], CELL, t);
        assert!(!c.step(t) && c.trail().is_none());
    }
}
