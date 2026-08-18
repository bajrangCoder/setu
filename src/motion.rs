//! Setu's small motion catalog.
//!
//! GPUI's built-in animation wrapper is ideal for one-shot entrances. Reversible
//! interactions (hover colors and layout changes) are instead driven from wall
//! time so rebuilding an element never restarts its animation.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnyElement, App, ElementId, Hsla, IntoElement, ParentElement, Rgba, SharedString,
    Styled, Window, div, px,
};

pub use gpui::AnimationExt;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubicBezier {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl CubicBezier {
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    fn coefficients(a: f32, b: f32) -> (f32, f32, f32) {
        let c = 3.0 * a;
        let b = 3.0 * (b - a) - c;
        let a = 1.0 - c - b;
        (a, b, c)
    }

    fn sample_x(self, t: f32) -> f32 {
        let (a, b, c) = Self::coefficients(self.x1, self.x2);
        ((a * t + b) * t + c) * t
    }

    fn sample_y(self, t: f32) -> f32 {
        let (a, b, c) = Self::coefficients(self.y1, self.y2);
        ((a * t + b) * t + c) * t
    }

    fn sample_x_derivative(self, t: f32) -> f32 {
        let (a, b, c) = Self::coefficients(self.x1, self.x2);
        (3.0 * a * t + 2.0 * b) * t + c
    }

    fn solve_t_for_x(self, x: f32) -> f32 {
        let mut t = x;
        for _ in 0..8 {
            let error = self.sample_x(t) - x;
            if error.abs() < 1e-6 {
                return t;
            }
            let derivative = self.sample_x_derivative(t);
            if derivative.abs() < 1e-6 {
                break;
            }
            t -= error / derivative;
        }

        let (mut low, mut high) = (0.0_f32, 1.0_f32);
        for _ in 0..32 {
            let middle = (low + high) / 2.0;
            if self.sample_x(middle) < x {
                low = middle;
            } else {
                high = middle;
            }
        }
        (low + high) / 2.0
    }

    pub fn eval(self, x: f32) -> f32 {
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }

        // GPUI asserts that easing output remains in the unit interval. f32
        // rounding can otherwise produce a value a hair above one near the end.
        self.sample_y(self.solve_t_for_x(x)).clamp(0.0, 1.0)
    }
}

pub const EASE_OUT_EXPO: CubicBezier = CubicBezier::new(0.16, 1.0, 0.3, 1.0);
pub const EASE: CubicBezier = CubicBezier::new(0.25, 0.1, 0.25, 1.0);
pub const EASE_OUT: CubicBezier = CubicBezier::new(0.0, 0.0, 0.58, 1.0);
pub const EASE_TAILWIND: CubicBezier = CubicBezier::new(0.4, 0.0, 0.2, 1.0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSpec {
    pub duration: Duration,
    pub curve: CubicBezier,
}

impl MotionSpec {
    pub const fn new(duration_ms: u64, curve: CubicBezier) -> Self {
        Self {
            duration: Duration::from_millis(duration_ms),
            curve,
        }
    }

    pub fn animation(self) -> Animation {
        Animation::new(self.duration).with_easing(move |t| self.curve.eval(t))
    }

    pub fn elapsed_progress(self, started: Instant) -> f32 {
        if self.duration.is_zero() {
            return 1.0;
        }
        self.curve
            .eval((started.elapsed().as_secs_f32() / self.duration.as_secs_f32()).clamp(0.0, 1.0))
    }
}

pub const FADE_IN: MotionSpec = MotionSpec::new(500, EASE_OUT_EXPO);
pub const MENU_IN: MotionSpec = MotionSpec::new(140, EASE);
pub const MENU_OUT: MotionSpec = MotionSpec::new(100, EASE);
pub const DIALOG_IN: MotionSpec = MotionSpec::new(180, EASE);
pub const HOVER_FADE: MotionSpec = MotionSpec::new(150, EASE_TAILWIND);
pub const TAB_SWITCH: MotionSpec = MotionSpec::new(130, EASE_OUT);
pub const SECTION_IN: MotionSpec = MotionSpec::new(150, EASE_OUT);
pub const STATUS_CHANGE: MotionSpec = MotionSpec::new(160, EASE_OUT);

static REDUCED_MOTION: AtomicBool = AtomicBool::new(false);

/// Setu-owned fallback for the accessibility flag. The pinned GPUI revision
/// does not yet expose `App::reduce_motion`, so all manual and one-shot motion
/// reads this single switch until that dependency is upgraded.
#[allow(dead_code)]
pub fn set_reduced_motion(reduced: bool) {
    REDUCED_MOTION.store(reduced, Ordering::Relaxed);
}

pub fn reduced_motion(_cx: &App) -> bool {
    REDUCED_MOTION.load(Ordering::Relaxed)
}

#[allow(dead_code)]
pub fn fade_in<E>(id: impl Into<ElementId>, element: E) -> AnyElement
where
    E: Styled + IntoElement + 'static,
{
    if REDUCED_MOTION.load(Ordering::Relaxed) {
        element.into_any_element()
    } else {
        element
            .with_animation(id, FADE_IN.animation(), |element, t| {
                element.relative().opacity(t).top(px(4.0 * (1.0 - t)))
            })
            .into_any_element()
    }
}

pub fn menu_in<E>(id: impl Into<ElementId>, element: E) -> AnyElement
where
    E: Styled + IntoElement + 'static,
{
    if REDUCED_MOTION.load(Ordering::Relaxed) {
        element.into_any_element()
    } else {
        element
            .with_animation(id, MENU_IN.animation(), |element, t| {
                element
                    .relative()
                    .opacity(0.3 + 0.7 * t)
                    .top(px(-2.0 * (1.0 - t)))
            })
            .into_any_element()
    }
}

pub fn menu_out<E>(id: impl Into<ElementId>, t: f32, element: E) -> AnyElement
where
    E: Styled + IntoElement + 'static,
{
    if REDUCED_MOTION.load(Ordering::Relaxed) {
        element.opacity(0.0).into_any_element()
    } else {
        element
            .with_animation(id, MENU_OUT.animation(), move |element, _| {
                element.relative().opacity(1.0 - t).top(px(-2.0 * t))
            })
            .into_any_element()
    }
}

pub fn dialog_in<E>(id: impl Into<ElementId>, element: E) -> AnyElement
where
    E: Styled + IntoElement + 'static,
{
    if REDUCED_MOTION.load(Ordering::Relaxed) {
        element.into_any_element()
    } else {
        element
            .with_animation(id, DIALOG_IN.animation(), |element, t| {
                element.relative().opacity(t).top(px(2.0 * (1.0 - t)))
            })
            .into_any_element()
    }
}

pub fn dialog_out<E>(id: impl Into<ElementId>, t: f32, element: E) -> AnyElement
where
    E: Styled + IntoElement + 'static,
{
    if REDUCED_MOTION.load(Ordering::Relaxed) {
        element.opacity(0.0).into_any_element()
    } else {
        element
            .with_animation(id, MENU_OUT.animation(), move |element, _| {
                element.relative().opacity(1.0 - t).top(px(2.0 * t))
            })
            .into_any_element()
    }
}

pub fn section_in<E>(id: impl Into<ElementId>, element: E) -> AnyElement
where
    E: IntoElement + 'static,
{
    let wrapper = div().w_full().overflow_hidden().child(element);
    if REDUCED_MOTION.load(Ordering::Relaxed) {
        wrapper.into_any_element()
    } else {
        wrapper
            .with_animation(id, SECTION_IN.animation(), |element, t| {
                element
                    .relative()
                    .opacity(0.78 + 0.22 * t)
                    .top(px(-3.0 * (1.0 - t)))
            })
            .into_any_element()
    }
}

pub fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

/// Wall-clock state for content that is replaced when a tab changes.
///
/// Unlike an element-id animation, restarting this state always replays the
/// transition—even when returning to a tab whose previous animation completed.
#[derive(Debug, Clone, Copy, Default)]
pub struct TabTransition {
    started: Option<Instant>,
}

impl TabTransition {
    pub fn restart(&mut self) {
        self.started = Some(Instant::now());
    }

    pub fn progress(self, reduced_motion: bool) -> f32 {
        if reduced_motion {
            return 1.0;
        }
        self.started
            .map(|started| TAB_SWITCH.elapsed_progress(started))
            .unwrap_or(1.0)
    }

    pub fn active(self, reduced_motion: bool) -> bool {
        !reduced_motion
            && self
                .started
                .is_some_and(|started| started.elapsed() < TAB_SWITCH.duration)
    }
}

/// Interruptible critically-damped spring for user-interface layout values.
/// Manual drags can snap with `set_immediate`; programmatic changes preserve
/// velocity so reversing direction never jumps.
#[derive(Debug, Clone, Copy)]
pub struct Spring {
    value: f32,
    target: f32,
    velocity: f32,
    updated_at: Instant,
}

impl Spring {
    const STIFFNESS: f32 = 420.0;
    const DAMPING: f32 = 41.0;

    pub fn new(value: f32) -> Self {
        Self {
            value,
            target: value,
            velocity: 0.0,
            updated_at: Instant::now(),
        }
    }

    fn step(&mut self) {
        let now = Instant::now();
        let elapsed = now
            .saturating_duration_since(self.updated_at)
            .as_secs_f32()
            .min(0.05);
        self.updated_at = now;
        if elapsed <= f32::EPSILON || self.settled(false) {
            return;
        }

        let steps = (elapsed / (1.0 / 120.0)).ceil().max(1.0) as usize;
        let dt = elapsed / steps as f32;
        for _ in 0..steps {
            let displacement = self.value - self.target;
            let acceleration = -Self::STIFFNESS * displacement - Self::DAMPING * self.velocity;
            self.velocity += acceleration * dt;
            self.value += self.velocity * dt;
        }

        if self.settled(false) {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }

    pub fn animate_to(&mut self, target: f32) {
        self.step();
        if (self.target - target).abs() <= f32::EPSILON {
            return;
        }
        self.target = target;
        self.updated_at = Instant::now();
    }

    pub fn set_immediate(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
        self.updated_at = Instant::now();
    }

    pub fn value(&mut self, reduced_motion: bool) -> f32 {
        if reduced_motion {
            self.set_immediate(self.target);
        } else {
            self.step();
        }
        self.value
    }

    pub fn target(self) -> f32 {
        self.target
    }

    pub fn settled(self, reduced_motion: bool) -> bool {
        reduced_motion || ((self.value - self.target).abs() < 0.1 && self.velocity.abs() < 0.1)
    }
}

#[derive(Debug, Clone, Copy)]
struct HoverEntry {
    origin: f32,
    target: f32,
    started: Instant,
    seen_frame: u64,
}

impl HoverEntry {
    fn value(self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed >= HOVER_FADE.duration {
            return self.target;
        }
        let t = HOVER_FADE
            .curve
            .eval(elapsed.as_secs_f32() / HOVER_FADE.duration.as_secs_f32());
        lerp(self.origin, self.target, t)
    }
}

#[derive(Default)]
struct HoverFades {
    entries: HashMap<String, HoverEntry>,
    frame: u64,
}

impl HoverFades {
    fn set(&mut self, key: &str, hovered: bool, reduced_motion: bool, now: Instant) {
        let target = if hovered { 1.0 } else { 0.0 };
        if target == 0.0 && !self.entries.contains_key(key) {
            return;
        }
        let current = self
            .entries
            .get(key)
            .map(|entry| entry.value(now))
            .unwrap_or(0.0);
        self.entries.insert(
            key.to_string(),
            HoverEntry {
                origin: if reduced_motion { target } else { current },
                target,
                started: now,
                seen_frame: self.frame,
            },
        );
    }

    fn value(&mut self, key: &str, now: Instant) -> f32 {
        let frame = self.frame;
        self.entries.get_mut(key).map_or(0.0, |entry| {
            entry.seen_frame = frame;
            entry.value(now)
        })
    }

    fn tick(&mut self, now: Instant) -> bool {
        self.frame += 1;
        let frame = self.frame;
        let mut active = false;
        self.entries.retain(|_, entry| {
            if entry.seen_frame + 1 < frame {
                return false;
            }
            let settled = now.saturating_duration_since(entry.started) >= HOVER_FADE.duration;
            active |= !settled;
            !(settled && entry.target == 0.0)
        });
        active
    }
}

thread_local! {
    static HOVER_FADES: RefCell<HoverFades> = RefCell::new(HoverFades::default());
}

pub fn hover_listener(
    key: impl Into<SharedString>,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let key = key.into();
    move |hovered, window, cx| {
        HOVER_FADES.with(|fades| {
            fades
                .borrow_mut()
                .set(&key, *hovered, reduced_motion(cx), Instant::now());
        });
        window.refresh();
    }
}

pub fn hover_blend(key: &str, rest: Hsla, hover: Hsla) -> Hsla {
    let t = HOVER_FADES.with(|fades| fades.borrow_mut().value(key, Instant::now()));
    mix(rest, hover, t)
}

/// Called once from the main render tail to keep only active hover tweens alive.
pub fn hover_fades_active() -> bool {
    HOVER_FADES.with(|fades| fades.borrow_mut().tick(Instant::now()))
}

/// Premultiplied sRGB interpolation avoids a grey fringe when fading from clear.
pub fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return from;
    }
    if t >= 1.0 {
        return to;
    }

    let (from, to) = (Rgba::from(from), Rgba::from(to));
    let alpha = lerp(from.a, to.a, t);
    if alpha <= f32::EPSILON {
        return Hsla::from(Rgba { a: 0.0, ..to });
    }
    Hsla::from(Rgba {
        r: lerp(from.r * from.a, to.r * to.a, t) / alpha,
        g: lerp(from.g * from.a, to.g * to.a, t) / alpha,
        b: lerp(from.b * from.a, to.b * to.a, t) / alpha,
        a: alpha,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_curves_stay_in_the_unit_interval() {
        for curve in [EASE_OUT_EXPO, EASE, EASE_OUT, EASE_TAILWIND] {
            for step in 0..=10_000 {
                let value = curve.eval(step as f32 / 10_000.0);
                assert!((0.0..=1.0).contains(&value));
            }
        }
    }

    #[test]
    fn spring_can_reverse_without_jumping() {
        let mut spring = Spring::new(300.0);
        spring.animate_to(0.0);
        let before = spring.value(false);
        spring.animate_to(300.0);
        let after = spring.value(false);
        assert!((before - after).abs() < 0.5);
    }

    #[test]
    fn reduced_motion_snaps_spring_to_target() {
        let mut spring = Spring::new(300.0);
        spring.animate_to(0.0);
        assert_eq!(spring.value(true), 0.0);
        assert!(spring.settled(true));
    }

    #[test]
    fn tab_transition_is_settled_until_restarted() {
        let mut transition = TabTransition::default();
        assert_eq!(transition.progress(false), 1.0);
        assert!(!transition.active(false));

        transition.restart();
        assert!(transition.progress(false) < 1.0);
        assert!(transition.active(false));
        assert_eq!(transition.progress(true), 1.0);
        assert!(!transition.active(true));
    }
}
