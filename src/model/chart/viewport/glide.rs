//! The chart gliding on after a pan is let go, as on TradingView: it keeps the speed the pointer
//! had and slows down over about half a second.
//!
//! The speed is in points a second across the screen, signed like the drag's `dx`, so the card
//! moves the chart by what [`Glide::step`] returns exactly as a drag would. The decay is
//! exponential and integrated exactly, so the distance does not depend on the frame rate.

/// How far back from the release the pointer's speed is measured, in seconds. Shorter would make
/// the speed jumpy; longer would carry a turn of the hand into the glide.
const WINDOW: f64 = 0.06;
/// A pointer that stood still this long before the release gives no glide: the user stopped it.
const STILL: f64 = 0.05;
/// The speed decays by `e` every this many seconds. Matched to a recording of TradingView, whose
/// glide loses about a fifth of its speed every frame at 30 frames a second.
const TIME_CONSTANT: f64 = 0.15;
/// Slower than this, in points a second, the glide is over (under a point every few frames).
const STOP_SPEED: f64 = 15.0;
/// A release slower than this starts none, so a careful placement does not drift.
const START_SPEED: f64 = 120.0;
/// The fastest glide, in points a second, so a flick cannot throw the chart across years.
const MAX_SPEED: f64 = 6000.0;

/// Where the pointer was during a pan: `(seconds, x in points)`, oldest first. Keeps only what the
/// speed is measured from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointerTrail {
    samples: Vec<(f64, f32)>,
}

impl PointerTrail {
    /// Records the pointer at `x` at time `now`.
    pub fn record(&mut self, now: f64, x: f32) {
        if !now.is_finite() || !x.is_finite() {
            return;
        }
        if let Some(last) = self.samples.last_mut()
            && last.0 >= now
        {
            *last = (now, x);
        } else {
            self.samples.push((now, x));
        }
        // One sample older than the window stays, so the window is always spanned.
        let keep_from = self
            .samples
            .iter()
            .rposition(|(time, _)| now - time >= WINDOW)
            .unwrap_or(0);
        self.samples.drain(..keep_from);
    }

    /// The glide a release at `now` starts, if the pointer was moving fast enough.
    pub fn release(&self, now: f64) -> Option<Glide> {
        let &(last_time, last_x) = self.samples.last()?;
        if now - last_time > STILL {
            return None;
        }
        let &(first_time, first_x) = self
            .samples
            .iter()
            .find(|(time, _)| last_time - time <= WINDOW)
            .filter(|(time, _)| *time < last_time)
            .or_else(|| self.samples.iter().rev().nth(1))?;
        let span = last_time - first_time;
        if span <= 0.0 {
            return None;
        }
        let speed = f64::from(last_x - first_x) / span;
        (speed.abs() >= START_SPEED).then(|| Glide {
            speed: speed.clamp(-MAX_SPEED, MAX_SPEED),
        })
    }
}

/// A chart moving on by itself after a pan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glide {
    /// Points a second, signed like a drag's `dx`.
    speed: f64,
}

impl Glide {
    /// Advances `dt` seconds: the points to move the chart by, or `None` once the glide is over.
    pub fn step(&mut self, dt: f64) -> Option<f32> {
        if !dt.is_finite() || dt < 0.0 || self.speed.abs() < STOP_SPEED {
            return None;
        }
        let kept = (-dt / TIME_CONSTANT).exp();
        let moved = self.speed * TIME_CONSTANT * (1.0 - kept);
        self.speed *= kept;
        Some(moved as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pointer moving at `speed` points a second, sampled every `every` seconds until `until`.
    fn trail(speed: f64, every: f64, until: f64) -> PointerTrail {
        let mut trail = PointerTrail::default();
        let mut time = 0.0;
        while time <= until + 1e-9 {
            trail.record(time, (speed * time) as f32);
            time += every;
        }
        trail
    }

    fn total(mut glide: Glide, dt: f64) -> f64 {
        let mut moved = 0.0;
        let mut frames = 0;
        while let Some(step) = glide.step(dt) {
            moved += f64::from(step);
            frames += 1;
            assert!(frames < 10_000, "a glide ends");
        }
        moved
    }

    #[test]
    fn a_flick_glides_on_in_the_direction_it_went() {
        let glide = trail(-1500.0, 1.0 / 60.0, 0.3)
            .release(0.3)
            .expect("a glide");
        assert!((glide.speed + 1500.0).abs() < 1.0, "{glide:?}");
    }

    #[test]
    fn a_pointer_held_still_before_the_release_gives_no_glide() {
        let trail = trail(1500.0, 1.0 / 60.0, 0.3);
        assert!(trail.release(0.3 + STILL * 2.0).is_none());
    }

    #[test]
    fn a_slow_placement_does_not_drift() {
        assert!(trail(40.0, 1.0 / 60.0, 0.3).release(0.3).is_none());
    }

    #[test]
    fn only_the_last_moments_set_the_speed() {
        let mut trail = PointerTrail::default();
        // Fast one way, then a slower turn back for the last 0.1 s.
        trail.record(0.0, 0.0);
        trail.record(0.2, 600.0);
        for frame in 1..=6 {
            let time = 0.2 + f64::from(frame) / 60.0;
            trail.record(time, 600.0 - 500.0 * (time - 0.2) as f32);
        }
        let glide = trail.release(0.3).expect("a glide");
        assert!((glide.speed + 500.0).abs() < 1.0, "{glide:?}");
    }

    #[test]
    fn the_distance_does_not_depend_on_the_frame_rate() {
        let glide = Glide { speed: 2000.0 };
        let at_30 = total(glide, 1.0 / 30.0);
        let at_144 = total(glide, 1.0 / 144.0);
        assert!((at_30 - at_144).abs() < 4.0, "{at_30} against {at_144}");
        // About speed × time constant, short of the tail cut off at the stop speed.
        assert!((at_30 - 2000.0 * TIME_CONSTANT).abs() < 5.0, "{at_30}");
    }

    #[test]
    fn a_glide_slows_every_frame_and_ends_within_a_second() {
        let mut glide = Glide { speed: 3000.0 };
        let mut last = f32::INFINITY;
        let mut elapsed = 0.0;
        while let Some(step) = glide.step(1.0 / 60.0) {
            assert!(step > 0.0 && step < last);
            last = step;
            elapsed += 1.0 / 60.0;
        }
        assert!(elapsed < 1.0, "{elapsed}");
    }

    #[test]
    fn a_flick_is_capped() {
        let glide = trail(1e6, 1.0 / 60.0, 0.1).release(0.1).unwrap();
        assert_eq!(glide.speed, MAX_SPEED);
    }
}
