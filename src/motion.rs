//! Movement: tabs that glide to their places, a highlight that slides, hovers
//! that fade. Everything follows its target and then stops; at rest there is
//! no timer and nothing is redrawn.

use crate::draw::Rect;
use crate::settings::{i, is, K};
use crate::win::Hit;
use std::cell::Cell;
use std::collections::HashMap;
use std::time::Instant;
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};

thread_local! { static SYSTEM: Cell<Option<bool>> = const { Cell::new(None) }; }
/// Windows' own switch for animations may have been changed.
pub fn forget() { SYSTEM.set(None) }
pub fn on() -> bool {
    if is(K::MOTION, "off") { return false; }
    is(K::MOTION, "on") || SYSTEM.get().unwrap_or_else(|| {
        let mut yes = windows::core::BOOL(1);
        unsafe { let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut yes).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)); }
        SYSTEM.set(Some(yes.as_bool()));
        yes.as_bool()
    })
}
/// Seconds for something that takes `ms` at normal speed.
pub fn secs(ms: f32) -> f32 { ms / 1000.0 * 100.0 / i(K::MOTION_SPEED).max(1) as f32 }
/// Quick to leave, slow to arrive.
pub fn ease(t: f32) -> f32 { 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3) }
/// Starts gently, for things that go away.
pub fn lerp(a: Rect, b: Rect, t: f32) -> Rect { let f = |a: f32, b: f32| a + (b - a) * t; Rect::new(f(a.l, b.l), f(a.t, b.t), f(a.r, b.r), f(a.b, b.b)) }

#[derive(Default)]
pub struct Motion {
    at: Option<Instant>,
    space: u32,
    scroll: f32,
    /// Go straight to where things belong at the next paint: the window changed size, say.
    pub snap: bool,
    cells: HashMap<Hit, (Rect, f32)>,
    glow: HashMap<Hit, f32>,
    /// Behind the tab in front.
    pub pill: Option<Rect>,
    slide: f32,
    load: (u32, f32),
    /// How far out the column is, 0 to 1. `None` until first drawn.
    pub side: Option<f32>,
}

pub struct Now<'a> { pub top: bool, pub scroll: f32, pub z: f32, pub live: Option<u32>, pub hover: Option<Hit>, pub space: (u32, usize), pub spaces: &'a [u32], pub load: f32, pub pinned: &'a dyn Fn(u32) -> bool }

fn hovered(h: Hit) -> Hit { match h { Hit::CloseTab(t) | Hit::Sound(t) => Hit::Tab(t), h => h } }

impl Motion {
    fn follow(now: &mut f32, to: f32, k: f32, near: f32, moving: &mut bool) {
        *now += (to - *now) * k;
        if (to - *now).abs() <= near { *now = to } else { *moving = true }
    }
    fn dt(&mut self) -> f32 {
        let t = Instant::now();
        self.at.replace(t).map(|a| t.duration_since(a).as_secs_f32()).unwrap_or(0.016).clamp(0.001, 0.034)
    }
    pub fn glow(&self, h: Hit) -> f32 { self.glow.get(&h).copied().unwrap_or(0.0) }
    pub fn alpha(&self, h: Hit) -> f32 { self.cells.get(&h).map_or(1.0, |c| c.1) * (1.0 - self.slide.abs()) }
    pub fn load(&self) -> f32 { self.load.1 }

    /// Moves everything on by one frame, and the cells to where they are now. True while there is more to come.
    pub fn step(&mut self, cells: &mut [(Hit, Rect)], n: Now) -> bool {
        let on = on();
        let k = |tau: f32, dt: f32| 1.0 - (-dt / secs(tau)).exp();
        let dt = self.dt();
        let mut moving = false;
        let new_space = self.space != n.space.0;
        if new_space {
            let was = n.spaces.iter().position(|s| *s == self.space);
            self.slide = if on && self.space != 0 { match was { Some(w) if w > n.space.1 => -1.0, _ => 1.0 } } else { 0.0 };
            self.space = n.space.0;
        }
        let snap = !on || std::mem::take(&mut self.snap) || self.cells.is_empty() || new_space;
        // Scrolled into view is not the same as new.
        let still = self.scroll == n.scroll;
        self.scroll = n.scroll;
        let (fast, glide) = (k(38.0, dt), k(52.0, dt));
        Self::follow(&mut self.slide, 0.0, glide, 0.01, &mut moving);
        let shift = self.slide * 26.0 * n.z;

        let mut live = None;
        let mut moved: HashMap<u32, (f32, f32)> = HashMap::new();
        let mut here = std::collections::HashSet::new();
        for (hit, r) in cells.iter_mut() {
            let listed = match *hit { Hit::Tab(t) => !(n.pinned)(t), Hit::NewTab => !n.top, _ => continue };
            let (sx, sy) = if !listed { (0.0, 0.0) } else if n.top { (n.scroll, 0.0) } else { (0.0, n.scroll) };
            let to = r.offset(sx, sy);
            here.insert(*hit);
            let (now, alpha) = self.cells.entry(*hit).or_insert_with(|| if snap || !still { (to, 1.0) } else { (if n.top { to.offset(-10.0 * n.z, 0.0) } else { to.offset(0.0, -8.0 * n.z) }, 0.0) });
            if snap { *now = to; *alpha = 1.0 } else {
                if n.top { now.t = to.t; now.b = to.b } else { now.l = to.l; now.r = to.r }
                for (a, b) in [(&mut now.l, to.l), (&mut now.t, to.t), (&mut now.r, to.r), (&mut now.b, to.b)] { Self::follow(a, b, glide, 0.4, &mut moving) }
                Self::follow(alpha, 1.0, glide, 0.02, &mut moving);
            }
            let shown = now.offset(shift - sx, -sy);
            if let Hit::Tab(t) = *hit {
                moved.insert(t, (shown.r - r.r, shown.t - r.t));
                if n.live == Some(t) { live = Some(to.offset(shift - sx, -sy)) }
            }
            *r = shown;
        }
        self.cells.retain(|h, _| here.contains(h));
        for (hit, r) in cells.iter_mut() {
            if let Hit::CloseTab(t) | Hit::Sound(t) = *hit { if let Some((x, y)) = moved.get(&t) { *r = r.offset(*x, *y) } }
        }
        self.pill = match (self.pill, live) {
            (Some(mut p), Some(to)) if !snap && still => {
                for (a, b) in [(&mut p.l, to.l), (&mut p.t, to.t), (&mut p.r, to.r), (&mut p.b, to.b)] { Self::follow(a, b, glide, 0.4, &mut moving) }
                Some(p)
            }
            (_, to) => to,
        };

        let over = n.hover.map(hovered);
        for h in [over, n.hover].into_iter().flatten() { self.glow.entry(h).or_insert(0.0); }
        self.glow.retain(|h, v| {
            let to = if Some(*h) == over || Some(*h) == n.hover { 1.0 } else { 0.0 };
            if on { Self::follow(v, to, fast, 0.02, &mut moving) } else { *v = to }
            *v > 0.0 || to > 0.0
        });

        let t = n.live.unwrap_or(0);
        // It only ever goes forwards, and leaves at once when the page is there.
        if self.load.0 != t || n.load <= 0.0 || n.load < self.load.1 || !on { self.load = (t, n.load) } else { Self::follow(&mut self.load.1, n.load, k(120.0, dt), 0.002, &mut moving) }
        if !moving { self.at = None; }
        moving
    }

    /// The column, on its way in or out. True while it moves.
    pub fn step_side(&mut self, to: f32) -> bool {
        let now = *self.side.get_or_insert(to);
        if now == to { return false; }
        if !on() { self.side = Some(to); return true; }
        let mut v = now;
        let dt = self.dt();
        Self::follow(&mut v, to, 1.0 - (-dt / secs(50.0)).exp(), 0.004, &mut false);
        self.side = Some(v);
        true
    }
}
