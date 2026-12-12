//! Time-based show/hide state machine for the floating bar.
//!
//! The bar slides up from below the screen edge and fades in; hiding is the
//! reverse with a shorter, snappier curve. All easing is pure maths so the
//! behaviour is unit-tested without a display server.

pub const ENTER_MS: u64 = 220;
pub const EXIT_MS: u64 = 180;
/// Time without pointer/keyboard interaction before the bar hides itself.
pub const IDLE_MS: u64 = 2500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Hidden,
    Entering,
    Shown,
    Leaving,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Anim {
    pub phase: Phase,
    pub started_ms: u64,
}

impl Anim {
    pub fn hidden() -> Anim {
        Anim {
            phase: Phase::Hidden,
            started_ms: 0,
        }
    }

    pub fn show(&mut self, now_ms: u64) {
        if matches!(self.phase, Phase::Hidden | Phase::Leaving) {
            self.phase = Phase::Entering;
            self.started_ms = now_ms;
        }
    }

    pub fn hide(&mut self, now_ms: u64) {
        match self.phase {
            Phase::Shown => {
                self.phase = Phase::Leaving;
                self.started_ms = now_ms;
            }
            Phase::Entering => {
                // Reversing mid-entrance must not jump the bar back to fully
                // visible. Choose an exit start time whose progress equals the
                // current entrance progress.
                let visible = self.progress(now_ms).clamp(0.0, 1.0);
                let elapsed = EXIT_MS as f32 * (1.0 - visible).cbrt();
                self.phase = Phase::Leaving;
                self.started_ms = now_ms.saturating_sub(elapsed as u64);
            }
            Phase::Hidden | Phase::Leaving => {}
        }
    }

    /// 0.0 = fully hidden below the edge, 1.0 = fully visible.
    pub fn progress(&self, now_ms: u64) -> f32 {
        let elapsed = now_ms.saturating_sub(self.started_ms);
        match self.phase {
            Phase::Hidden => 0.0,
            Phase::Shown => 1.0,
            Phase::Entering => ease_out_cubic((elapsed as f32 / ENTER_MS as f32).min(1.0)),
            Phase::Leaving => 1.0 - ease_in_cubic((elapsed as f32 / EXIT_MS as f32).min(1.0)),
        }
    }

    /// Move to the steady state once a transition has finished.
    pub fn advance(&mut self, now_ms: u64) {
        let elapsed = now_ms.saturating_sub(self.started_ms);
        match self.phase {
            Phase::Entering if elapsed >= ENTER_MS => self.phase = Phase::Shown,
            Phase::Leaving if elapsed >= EXIT_MS => self.phase = Phase::Hidden,
            _ => {}
        }
    }
}

pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

pub fn ease_in_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entrance_is_monotonic_and_completes_exactly() {
        let mut anim = Anim::hidden();
        assert_eq!(anim.progress(0), 0.0);

        anim.show(1000);
        let mut previous = 0.0;
        for t in 1000..=1220 {
            let p = anim.progress(t);
            assert!(p >= previous, "progress went backwards at {t}: {p} < {previous}");
            assert!((0.0..=1.0).contains(&p));
            previous = p;
        }
        anim.advance(1220);
        assert_eq!(anim.phase, Phase::Shown);
        assert_eq!(anim.progress(5000), 1.0);
    }

    #[test]
    fn exit_is_shorter_and_ends_hidden() {
        let mut anim = Anim {
            phase: Phase::Shown,
            started_ms: 0,
        };
        anim.hide(2000);
        assert_eq!(anim.progress(2000), 1.0);
        let mid = anim.progress(2000 + EXIT_MS / 2);
        assert!(mid > 0.0 && mid < 1.0);
        anim.advance(2000 + EXIT_MS);
        assert_eq!(anim.phase, Phase::Hidden);
        assert_eq!(anim.progress(9000), 0.0);
    }

    #[test]
    fn hide_during_entrance_reverses_without_jumping() {
        let mut anim = Anim::hidden();
        anim.show(0);
        let before = anim.progress(110);
        anim.hide(110);
        let after = anim.progress(110);
        assert!((before - after).abs() < 1e-4, "{before} vs {after}");
        // ...and it keeps moving down from there instead of bouncing up.
        assert!(anim.progress(140) < after);
    }
}