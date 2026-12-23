//! Menus, drawn like the rest of the window: what a right click offers, what is in a
//! folder of bookmarks, what the profile card's buttons open.
//!
//! One small window for each menu that is open, the first of them with the keyboard.
//! What they show is handed over when they open, so painting them never needs the app.

use crate::app::{self, later, App};
use crate::draw::{self, Canvas, Palette, Rect, Style};
use crate::settings::{i, K};
use crate::win::{self, dpi, Item};
use std::cell::{Cell, RefCell};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("RusearchMenu");
const PAD: f32 = 4.0;
const ROW: f32 = 30.0;
const LINE: f32 = 9.0;
/// At both ends of a menu too long for the screen: says there is more, and brings it when rested on.
const EDGE: f32 = 14.0;
const T_OPEN: usize = 1;
const T_ROLL: usize = 2;

type Run = Box<dyn FnOnce(&mut App)>;
enum Kind { Line, Row(Option<Run>), Sub(Vec<Entry>) }
struct Entry { text: String, dot: Option<u32>, kind: Kind }

/// One menu on the screen: where, where each row starts (and the last ends), which is lit and which has its own menu open.
struct Level { hwnd: isize, at: RECT, tops: Vec<f32>, hot: Option<usize>, open: Option<usize>, scroll: f32, tracking: bool }

/// `levels[n + 1]` shows what is inside row `levels[n].open`.
struct Menu { owner: isize, at: Option<(i32, i32)>, z: f32, items: Vec<Entry>, levels: Vec<Level>, aim: Option<(usize, usize)>, edge: Option<(usize, f32)>, last: (i32, i32), born: Instant }

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
    /// Whose menu was put away last, where it hung from, and when.
    static SHUT: Cell<Option<(isize, (i32, i32), Instant)>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
enum Step { Up, Down, Home, End }

fn hw(h: isize) -> HWND { HWND(h as *mut _) }
fn size(z: f32) -> f32 { i(K::FONT_SZ) as f32 * z }
/// With the menu, unless it is in use further up the stack.
fn menu<R>(f: impl FnOnce(&mut Menu) -> R) -> Option<R> { MENU.with(|m| m.try_borrow_mut().ok().and_then(|mut m| m.as_mut().map(f))) }
fn take(only: Option<isize>) -> Option<Menu> {
    MENU.with(|m| m.try_borrow_mut().ok().and_then(|mut m| m.take_if(|m| only.is_none_or(|h| m.levels.first().is_some_and(|l| l.hwnd == h)))))
}
fn inside(r: RECT, p: (i32, i32)) -> bool { p.0 >= r.left && p.0 < r.right && p.1 >= r.top && p.1 < r.bottom }

fn entries(items: Vec<Item>) -> Vec<Entry> {
    items.into_iter().map(|x| {
        let (text, dot, kind) = match x {
            Item::Line => (String::new(), None, Kind::Line),
            Item::Row(t, f) => (t, None, Kind::Row(Some(f))),
            Item::Dot(c, t, f) => (t, Some(c), Kind::Row(Some(f))),
            Item::Sub(t, inner) => (t, None, Kind::Sub(entries(inner))),
        };
        // Callers double it, as Windows' own menus wanted.
        Entry { text: text.replace("&&", "&"), dot, kind }
    }).collect()
}
fn is_sub(e: &Entry) -> bool { matches!(e.kind, Kind::Sub(_)) }
fn is_line(e: &Entry) -> bool { matches!(e.kind, Kind::Line) }

/// Where the arrow keys go next, past the lines and round the ends.
fn next(rows: &[Entry], hot: Option<usize>, how: Step) -> Option<usize> {
    let all: Vec<usize> = rows.iter().enumerate().filter(|(_, e)| !is_line(e)).map(|(n, _)| n).collect();
    let len = all.len();
    if len == 0 { return None; }
    let n = match (how, hot.and_then(|h| all.iter().position(|n| *n == h))) {
        (Step::Home, _) | (Step::Down, None) => 0,
        (Step::End, _) | (Step::Up, None) => len - 1,
        (Step::Down, Some(a)) => (a + 1) % len,
        (Step::Up, Some(a)) => (a + len - 1) % len,
    };
    all.get(n).copied()
}
/// The next row that starts with a letter, round the end.
fn jump(rows: &[Entry], hot: Option<usize>, ch: char) -> Option<usize> {
    let from = hot.map_or(0, |h| h + 1).min(rows.len());
    (from..rows.len()).chain(0..from).find(|n| rows.get(*n).is_some_and(|e| !is_line(e) && e.text.trim_start().chars().next().is_some_and(|c| c.to_lowercase().eq(ch.to_lowercase()))))
}
fn tops(rows: &[Entry], z: f32) -> Vec<f32> {
    let mut y = 0.0;
    let mut v: Vec<f32> = rows.iter().map(|e| { let t = y; y += ((if is_line(e) { LINE } else { ROW }) * z).round(); t }).collect();
    v.push(y);
    v
}
/// How wide a menu is, and how tall where the screen has `room`.
fn measure(rows: &[Entry], tops: &[f32], z: f32, room: i32) -> (i32, i32) {
    let px = |v: f32| (v * z).round();
    let text = Style::new(size(z), 0);
    let widest = rows.iter().map(|e| draw::measure(&e.text, &text)).fold(0.0, f32::max);
    let lead = if rows.iter().any(|e| e.dot.is_some()) { px(20.0) } else { 0.0 };
    let end = if rows.iter().any(is_sub) { px(28.0) } else { px(12.0) };
    let wide = (widest + lead + end + px(12.0 + 2.0 * PAD)).max(px(180.0)).min(px(360.0));
    (wide as i32, ((tops.last().copied().unwrap_or(0.0) + 2.0 * px(PAD)) as i32).min(room).max(1))
}
/// The part of the screen a menu may use: the monitor it hangs on, less the taskbar.
fn work(r: RECT) -> RECT {
    let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { let _ = GetMonitorInfoW(MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST), &mut m); }
    if m.rcWork.right > m.rcWork.left && m.rcWork.bottom > m.rcWork.top { m.rcWork } else { RECT { left: r.left - 4000, top: r.top - 4000, right: r.left + 4000, bottom: r.top + 4000 } }
}
/// A menu hanging from a point: below it and to its right, or the other way where the screen ends.
fn hang(p: (i32, i32), (w, t): (i32, i32), k: RECT) -> RECT {
    let x = if p.0 + w <= k.right { p.0 } else { p.0 - w };
    let y = if p.1 + t <= k.bottom { p.1 } else if p.1 - t >= k.top { p.1 - t } else { k.bottom - t };
    let (x, y) = (x.min(k.right - w).max(k.left), y.min(k.bottom - t).max(k.top));
    RECT { left: x, top: y, right: x + w, bottom: y + t }
}
/// One opening beside a row of another, a little over it, its first row level with that row.
fn beside(row: RECT, (w, t): (i32, i32), lap: i32, pad: i32, k: RECT) -> RECT {
    let x = if row.right - lap + w <= k.right { row.right - lap } else { row.left + lap - w };
    let (x, y) = (x.min(k.right - w).max(k.left), (row.top - pad).min(k.bottom - t).max(k.top));
    RECT { left: x, top: y, right: x + w, bottom: y + t }
}

impl Level {
    fn new(hwnd: isize, at: RECT, tops: Vec<f32>) -> Level { Level { hwnd, at, tops, hot: None, open: None, scroll: 0.0, tracking: false } }
    /// The room the rows have: less at both ends when they don't all fit.
    fn view(&self, z: f32) -> Rect {
        let (w, t, pad) = ((self.at.right - self.at.left) as f32, (self.at.bottom - self.at.top) as f32, (PAD * z).round());
        let edge = if self.tops.last().copied().unwrap_or(0.0) > t - 2.0 * pad { (EDGE * z).round() } else { 0.0 };
        Rect::new(pad, pad + edge, w - pad, t - pad - edge)
    }
    fn over(&self, z: f32) -> f32 { (self.tops.last().copied().unwrap_or(0.0) - self.view(z).h()).max(0.0) }
    fn cell(&self, z: f32, n: usize) -> Option<Rect> {
        let v = self.view(z);
        Some(Rect::new(v.l, v.t + self.tops.get(n)? - self.scroll, v.r, v.t + self.tops.get(n + 1)? - self.scroll))
    }
    fn row_at(&self, z: f32, x: f32, y: f32) -> Option<usize> {
        let v = self.view(z);
        if !v.contains(x, y) { return None; }
        let y = y - v.t + self.scroll;
        self.tops.windows(2).position(|w| y >= w[0] && y < w[1])
    }
    /// Brings a row into sight.
    fn show(&mut self, z: f32, n: usize) {
        if let (Some(&top), Some(&end)) = (self.tops.get(n), self.tops.get(n + 1)) { self.scroll = self.scroll.max(end - self.view(z).h()).min(top).max(0.0) }
    }
}

impl Menu {
    fn rows(&self, n: usize) -> &[Entry] {
        let mut v = &self.items[..];
        for l in self.levels.iter().take(n) { match l.open.and_then(|o| v.get(o)) { Some(Entry { kind: Kind::Sub(inner), .. }) => v = inner, _ => return &[] } }
        v
    }
    /// What a row does, taken from it: the menu is on its way out.
    fn run(&mut self, n: usize, row: usize) -> Option<Run> {
        let mut v = &mut self.items[..];
        for l in self.levels.iter().take(n) {
            let w = v;
            v = match w.get_mut(l.open?) { Some(Entry { kind: Kind::Sub(inner), .. }) => &mut inner[..], _ => return None };
        }
        match v.get_mut(row) { Some(Entry { kind: Kind::Row(f), .. }) => f.take(), _ => None }
    }
    fn timer(&self, id: usize, ms: Option<u32>) {
        let Some(l) = self.levels.first() else { return };
        unsafe { match ms { Some(ms) => { SetTimer(Some(hw(l.hwnd)), id, ms, None); } None => { let _ = KillTimer(Some(hw(l.hwnd)), id); } } }
    }
    /// Puts away the menus from the `n`th on.
    fn cut(&mut self, n: usize) {
        if n == 0 || n >= self.levels.len() { return; }
        let gone: Vec<isize> = self.levels.split_off(n).iter().rev().map(|l| l.hwnd).collect();
        if let Some(l) = self.levels.last_mut() { l.hot = l.hot.or(l.open); l.open = None; win::invalidate(l.hwnd) }
        if self.aim.is_some_and(|(a, _)| a >= n) { self.aim = None }
        if self.edge.is_some_and(|(a, _)| a >= n) { self.edge = None }
        later(move || for h in gone { unsafe { let _ = DestroyWindow(hw(h)); } });
    }
    fn away(self) {
        let gone: Vec<isize> = self.levels.iter().rev().map(|l| l.hwnd).collect();
        later(move || for h in gone { unsafe { let _ = DestroyWindow(hw(h)); } });
    }
    /// Makes row `row` of menu `n` the one whose menu is open, if it has one: any other goes.
    fn enter(&mut self, n: usize, row: usize, keys: bool) {
        if self.levels.get(n).is_none_or(|l| l.open == Some(row)) { return; }
        self.cut(n + 1);
        let z = self.z;
        let Some((under, cell)) = self.levels.get(n).and_then(|l| Some((l.hwnd, l.cell(z, row).map(|c| RECT { left: l.at.left, right: l.at.right, top: l.at.top + c.t as i32, bottom: l.at.top + c.b as i32 })?))) else { return };
        let Some(Entry { kind: Kind::Sub(inner), .. }) = self.rows(n).get(row) else { return };
        if inner.is_empty() { return; }
        let (k, tops, first) = (work(cell), tops(inner, z), next(inner, None, Step::Home));
        let at = beside(cell, measure(inner, &tops, z, k.bottom - k.top), (3.0 * z) as i32, (PAD * z).round() as i32, k);
        let Some(hwnd) = make(under, true) else { return };
        let mut l = Level::new(hwnd, at, tops);
        if keys { l.hot = first }
        self.levels.push(l);
        if let Some(l) = self.levels.get_mut(n) { l.open = Some(row); win::invalidate(l.hwnd) }
        later(move || unsafe { put(hwnd, at, z, false) });
    }
    /// The pointer is at `p` on the screen: lights what is under it, and says which row that is.
    fn hover(&mut self, p: (i32, i32)) -> Option<(usize, usize)> {
        let z = self.z;
        let before: Vec<Option<usize>> = self.levels.iter().map(|l| l.hot).collect();
        let over = self.levels.iter().enumerate().rev().find(|(_, l)| inside(l.at, p)).map(|(n, l)| (n, (p.0 - l.at.left) as f32, (p.1 - l.at.top) as f32));
        let hit = over.and_then(|(n, x, y)| { let row = self.levels.get(n)?.row_at(z, x, y)?; (!is_line(self.rows(n).get(row)?)).then_some((n, row)) });
        // The row a menu hangs from stays lit while the pointer is in that menu.
        for (j, l) in self.levels.iter_mut().enumerate() {
            l.hot = match (over, hit) { (_, Some((n, row))) if n == j => Some(row), (Some((n, ..)), _) if j > n => None, _ => l.open };
        }
        // Resting on a row opens what it has and puts away what another had; passing over it on the way to an open menu doesn't.
        let want = hit.filter(|(n, row)| self.levels.get(*n).is_some_and(|l| l.open != Some(*row)) && (self.levels.len() > n + 1 || self.rows(*n).get(*row).is_some_and(is_sub)));
        if want != self.aim { self.aim = want; self.timer(T_OPEN, want.map(|(n, _)| if self.levels.len() > n + 1 { 300 } else { 150 })) }
        let edge = over.and_then(|(n, _, y)| {
            let l = self.levels.get(n)?;
            let v = l.view(z);
            if l.over(z) <= 0.0 { None } else if y < v.t { Some((n, -1.0)) } else if y >= v.b { Some((n, 1.0)) } else { None }
        });
        if edge != self.edge { self.edge = edge; self.timer(T_ROLL, edge.map(|_| 40)) }
        for (l, was) in self.levels.iter().zip(before) { if l.hot != was { win::invalidate(l.hwnd) } }
        hit
    }
    fn roll(&mut self, n: usize, by: f32) {
        let z = self.z;
        let Some(l) = self.levels.get_mut(n) else { return };
        let to = (l.scroll + by).min(l.over(z)).max(0.0);
        if to == l.scroll { return; }
        l.scroll = to;
        win::invalidate(l.hwnd);
        // What hung from a row is no longer beside it.
        self.cut(n + 1);
        self.hover(self.last);
    }
    fn light(&mut self, n: usize, to: Option<usize>) {
        let z = self.z;
        let Some(l) = self.levels.get_mut(n) else { return };
        l.hot = to;
        if let Some(to) = to { l.show(z, to) }
        win::invalidate(l.hwnd);
    }
}

/// Shows a menu and runs what is picked from it: at the pointer, or at a place in the window.
pub(crate) fn open(h: isize, items: Vec<Item>, at: Option<(i32, i32)>) {
    // The press that put it away is followed by the release that would bring it back.
    if at.is_some() && SHUT.get().is_some_and(|(o, a, t)| o == h && Some(a) == at && t.elapsed().as_millis() < 300) { return; }
    let items = entries(items);
    if items.is_empty() { return close(); }
    let mut last = POINT::default();
    unsafe { let _ = GetCursorPos(&mut last); }
    let mut p = at.map_or(last, |(x, y)| POINT { x, y });
    if at.is_some() { unsafe { let _ = ClientToScreen(hw(h), &mut p); } }
    let z = dpi(h) as f32 / 96.0;
    let (k, tops) = (work(RECT { left: p.x, top: p.y, right: p.x + 1, bottom: p.y + 1 }), tops(&items, z));
    let r = hang((p.x, p.y), measure(&items, &tops, z, k.bottom - k.top), k);
    let Some(hwnd) = make(h, false) else { return close() };
    let m = Menu { owner: h, at, z, items, levels: vec![Level::new(hwnd, r, tops)], aim: None, edge: None, last: (last.x, last.y), born: Instant::now() };
    let Ok(old) = MENU.with(|k| k.try_borrow_mut().map(|mut k| k.replace(m))) else { return later(move || unsafe { let _ = DestroyWindow(hw(hwnd)); }) };
    later(move || unsafe { put(hwnd, r, z, true) });
    // One it takes the place of goes after it is up: going first, it would hand the keyboard to the page, which then takes it from this one.
    if let Some(old) = old { old.away() }
}

/// Puts the menu away, if one is out. Nothing of it runs.
pub fn close() { shut(None) }
fn shut(only: Option<isize>) {
    let Some(m) = take(only) else { return };
    if let Some(at) = m.at { SHUT.set(Some((m.owner, at, Instant::now()))) }
    m.away();
}
fn pick(n: usize, row: usize) {
    let Some(f) = menu(|k| k.run(n, row)).flatten() else { return };
    // First away, which gives the window back the keyboard: what was picked is for the window in front.
    if let Some(m) = take(None) { m.away() }
    app::push(app::Job::App(f));
}

fn make(owner: isize, inner: bool) -> Option<isize> {
    static ONCE: std::sync::Once = std::sync::Once::new();
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        ONCE.call_once(|| { RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), lpszClassName: CLASS, style: CS_DROPSHADOW, ..Default::default() }); });
        // Only the first takes the keyboard: the others are above the one they hang from, and it goes with them.
        let style = if inner { WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE } else { WS_EX_TOOLWINDOW };
        Some(CreateWindowExW(style, CLASS, w!(""), WS_POPUP, 0, 0, 0, 0, Some(hw(owner)), None, Some(inst), None).ok()?.0 as isize)
    }
}
/// Never from inside the app or the menu: showing a window calls back into both.
unsafe fn put(h: isize, r: RECT, z: f32, first: bool) {
    let (wide, tall) = (r.right - r.left, r.bottom - r.top);
    let _ = SetWindowPos(hw(h), None, r.left, r.top, wide, tall, SWP_NOZORDER | SWP_NOACTIVATE);
    // Windows 11 rounds it itself, and smoothly; the line round it is ours.
    let (round, none) = (DWMWCP_ROUND, DWMWA_COLOR_NONE);
    if DwmSetWindowAttribute(hw(h), DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4).is_err() { crate::web::round(hw(h), wide, tall, (8.0 * z) as i32) }
    let _ = DwmSetWindowAttribute(hw(h), DWMWA_BORDER_COLOR, &none as *const _ as _, 4);
    let _ = ShowWindow(hw(h), if first { SW_SHOW } else { SW_SHOWNOACTIVATE });
    if first { let _ = SetForegroundWindow(hw(h)); }
}

/// An arrowhead of two lines, pointing the way of `(dx, dy)`.
fn arrow(c: &Canvas, x: f32, y: f32, (dx, dy): (f32, f32), s: f32, color: u32, z: f32) {
    for side in [-1.0, 1.0] { c.line(x - dx * s / 2.0 + dy * s * side, y - dy * s / 2.0 + dx * s * side, x + dx * s / 2.0, y + dy * s / 2.0, 1.3 * z, color) }
}

fn paint(h: isize) {
    let done = menu(|k| {
        let Some((n, l)) = k.levels.iter().enumerate().find(|(_, l)| l.hwnd == h) else { return false };
        let (p, z, rows) = (Palette::now(), k.z, k.rows(n));
        let px = |v: f32| (v * z).round();
        let (all, view) = (Rect::new(0.0, 0.0, (l.at.right - l.at.left) as f32, (l.at.bottom - l.at.top) as f32), l.view(z));
        let text = Style::new(size(z), p.ink);
        let lead = if rows.iter().any(|e| e.dot.is_some()) { px(20.0) } else { 0.0 };
        draw::paint(hw(h), |c, _| {
            c.fill(all, p.ground);
            c.stroke_round(all, px(8.0), draw::mix(p.ground, p.ink, 0.16), 1.0, z.round().max(1.0));
            c.clip(view, || for (n, e) in rows.iter().enumerate() {
                let Some(r) = l.cell(z, n).filter(|r| c.sees(*r)) else { continue };
                if is_line(e) { c.fill(Rect::at(r.l + px(8.0), r.t + (r.h() / 2.0).floor(), r.w() - px(16.0), z.round().max(1.0)), p.hairline); continue; }
                if l.hot == Some(n) || l.open == Some(n) { c.round(r, px(5.0), p.ink, 0.07) }
                if let Some(d) = e.dot { c.round(Rect::at(r.l + px(12.0), r.t + ((r.h() - px(10.0)) / 2.0).round(), px(10.0), px(10.0)), px(5.0), d, 1.0) }
                c.text(&e.text, Rect { l: r.l + px(12.0) + lead, r: r.r - px(if is_sub(e) { 28.0 } else { 12.0 }), ..r }, &text);
                if is_sub(e) { arrow(c, r.r - px(14.0), (r.t + r.b) / 2.0, (1.0, 0.0), px(4.0), p.muted, z) }
            });
            let mid = (all.l + all.r) / 2.0;
            if l.scroll > 0.0 { arrow(c, mid, (all.t + view.t) / 2.0, (0.0, -1.0), px(4.0), p.muted, z) }
            if l.scroll < l.over(z) { arrow(c, mid, (all.b + view.b) / 2.0, (0.0, 1.0), px(4.0), p.muted, z) }
        });
        true
    });
    if done != Some(true) { unsafe { let _ = ValidateRect(Some(hw(h)), None); } }
}

/// Wherever the pointer went while pressed, the menu under it is the one meant: a press on one row can be let go on another, in another menu.
fn mouse(hwnd: HWND, m: u32, lp: LPARAM) {
    let h = hwnd.0 as isize;
    let mut p = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut p);
        match m { WM_LBUTTONDOWN | WM_RBUTTONDOWN => { SetCapture(hwnd); } WM_LBUTTONUP | WM_RBUTTONUP => { let _ = ReleaseCapture(); } _ => {} }
    }
    let p = (p.x, p.y);
    let mut run = None;
    let fresh = menu(|k| {
        // A window that comes or goes under a pointer at rest says it moved, and would take the row the keys were on.
        if m != WM_MOUSEMOVE || k.last != p {
            k.last = p;
            let hit = k.hover(p);
            if let (Some((n, row)), true) = (hit, m != WM_MOUSEMOVE) {
                if k.rows(n).get(row).is_some_and(is_sub) { k.aim = None; k.enter(n, row, false) } else if matches!(m, WM_LBUTTONUP | WM_RBUTTONUP) { run = hit }
            }
        }
        k.levels.iter_mut().find(|l| l.hwnd == h).is_some_and(|l| !std::mem::replace(&mut l.tracking, true))
    });
    if fresh == Some(true) { unsafe { let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 }); } }
    if let Some((n, row)) = run { pick(n, row) }
}

fn key(vk: VIRTUAL_KEY) {
    let (mut run, mut out) = (None, false);
    menu(|k| {
        let n = k.levels.len().saturating_sub(1);
        let hot = k.levels.last().and_then(|l| l.hot);
        let sub = hot.and_then(|row| k.rows(n).get(row)).map(is_sub);
        k.aim = None;
        k.timer(T_OPEN, None);
        match (vk, hot, sub) {
            (VK_UP | VK_DOWN | VK_HOME | VK_END, ..) => {
                let to = next(k.rows(n), hot, match vk { VK_UP => Step::Up, VK_DOWN => Step::Down, VK_HOME => Step::Home, _ => Step::End });
                k.light(n, to)
            }
            (VK_RIGHT | VK_RETURN, Some(row), Some(true)) => k.enter(n, row, true),
            (VK_RETURN, Some(row), Some(false)) => run = Some((n, row)),
            (VK_LEFT | VK_ESCAPE, ..) if n > 0 => k.cut(n),
            (VK_ESCAPE, ..) => out = true,
            _ => {}
        }
    });
    if out { close() }
    if let Some((n, row)) = run { pick(n, row) }
}

unsafe extern "system" fn proc(hwnd: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let h = hwnd.0 as isize;
    let zero = LRESULT(0);
    match m {
        WM_PAINT => { paint(h); zero }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP => { mouse(hwnd, m, lp); zero }
        // The row stays aimed at: what it has still opens, as it does in Windows' own menus.
        WM_MOUSELEAVE => {
            menu(|k| {
                let n = k.levels.iter().position(|l| l.hwnd == h);
                if let Some(l) = n.and_then(|n| k.levels.get_mut(n)) { l.tracking = false; if l.hot != l.open { l.hot = l.open; win::invalidate(h) } }
                if n.is_some() && k.edge.map(|e| e.0) == n { k.edge = None; k.timer(T_ROLL, None) }
            });
            zero
        }
        WM_MOUSEWHEEL => {
            let (by, p) = ((wp.0 >> 16) as i16 as f32 / 120.0, (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32));
            menu(|k| { let n = k.levels.iter().rposition(|l| inside(l.at, p)).unwrap_or(k.levels.len().saturating_sub(1)); k.roll(n, -by * 3.0 * (ROW * k.z).round()) });
            zero
        }
        WM_TIMER => {
            menu(|k| match wp.0 {
                T_OPEN => { k.timer(T_OPEN, None); if let Some((n, row)) = k.aim.take() { k.enter(n, row, false) } }
                _ => match k.edge { Some((n, way)) => k.roll(n, way * (ROW * k.z / 3.0).round()), None => k.timer(T_ROLL, None) },
            });
            zero
        }
        WM_KEYDOWN => { key(VIRTUAL_KEY(wp.0 as u16)); zero }
        WM_SYSKEYDOWN => { close(); zero }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                menu(|k| { let n = k.levels.len().saturating_sub(1); if let Some(to) = jump(k.rows(n), k.levels.last().and_then(|l| l.hot), ch) { k.light(n, Some(to)) } });
            }
            zero
        }
        WM_MOUSEACTIVATE if menu(|k| k.levels.first().is_some_and(|l| l.hwnd != h)) == Some(true) => LRESULT(MA_NOACTIVATE as isize),
        WM_ACTIVATE if wp.0 & 0xffff == 0 => {
            // A page given the keyboard just before the menu came up takes it a moment later, with no button pressed: the menu takes it back.
            let pressed = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|k| GetAsyncKeyState(k.0 as i32) < 0);
            match menu(|k| (k.levels.iter().any(|l| l.hwnd == lp.0), k.owner == lp.0 && !pressed && k.born.elapsed().as_millis() < 300)) {
                // One of its own menus.
                Some((true, _)) => {}
                Some((_, true)) => later(move || { let _ = SetForegroundWindow(hwnd); }),
                _ => shut(Some(h)),
            }
            zero
        }
        // The window behind keeps the look of the one in use.
        WM_NCACTIVATE => { if let Some(o) = menu(|k| k.owner) { SendMessageW(hw(o), WM_NCACTIVATE, Some(WPARAM(1)), None); } LRESULT(1) }
        WM_CLOSE => { shut(Some(h)); zero }
        // Its window closed, and took it along with the menus inside it.
        WM_DESTROY => { drop(take(Some(h))); zero }
        _ => DefWindowProcW(hwnd, m, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Vec<Entry> {
        entries(vec![win::row("Pin", |_| {}), win::row("Rock && roll", |_| {}), Item::Line, Item::Sub("Colour".into(), vec![Item::Dot(0xff0000, "Red".into(), Box::new(|_| {})), win::row("  plain", |_| {})]), win::row("pot", |_| {})])
    }
    #[test]
    fn the_keys_walk_the_rows() {
        let v = list();
        assert_eq!(v[1].text, "Rock & roll");
        assert_eq!(next(&v, None, Step::Down), Some(0));
        assert_eq!(next(&v, None, Step::Up), Some(4));
        assert_eq!(next(&v, Some(1), Step::Down), Some(3));
        assert_eq!(next(&v, Some(3), Step::Up), Some(1));
        assert_eq!(next(&v, Some(4), Step::Down), Some(0));
        assert_eq!(next(&v, Some(0), Step::Up), Some(4));
        assert_eq!(next(&v, Some(2), Step::End), Some(4));
        // A row that is no longer there, or never could be lit.
        assert_eq!(next(&v, Some(9), Step::Down), Some(0));
        assert_eq!(next(&v[2..3], None, Step::Down), None);
        assert_eq!(next(&[], Some(0), Step::Home), None);
        assert_eq!(jump(&v, None, 'p'), Some(0));
        assert_eq!(jump(&v, Some(0), 'P'), Some(4));
        assert_eq!(jump(&v, Some(4), 'p'), Some(0));
        assert_eq!(jump(&v, Some(9), 'c'), Some(3));
        assert_eq!(jump(&v, None, 'x'), None);
        let Kind::Sub(inner) = &v[3].kind else { panic!() };
        assert_eq!((inner[0].dot, jump(inner, None, 'p')), (Some(0xff0000), Some(1)));
    }
    #[test]
    fn what_is_picked_is_taken_once() {
        let mut m = Menu { owner: 0, at: None, z: 1.0, items: list(), levels: vec![Level::new(0, RECT::default(), vec![]), Level::new(0, RECT::default(), vec![])], aim: None, edge: None, last: (0, 0), born: Instant::now() };
        m.levels[0].open = Some(3);
        assert_eq!((m.rows(0).len(), m.rows(1).len(), m.rows(2).len()), (5, 2, 0));
        assert!(m.run(0, 2).is_none() && m.run(0, 3).is_none() && m.run(1, 5).is_none());
        assert!(m.run(1, 0).is_some() && m.run(1, 0).is_none());
        // The row it hung from is gone.
        m.levels[0].open = Some(7);
        assert!(m.rows(1).is_empty() && m.run(1, 1).is_none());
    }
    #[test]
    fn long_ones_scroll() {
        let rows: Vec<Entry> = entries((0..100).map(|n| if n == 1 { Item::Line } else { win::row("x", |_| {}) }).collect());
        let t = tops(&rows, 1.0);
        assert_eq!((t.len(), t[1], t[2], t[100]), (101, 30.0, 39.0, 2979.0));
        let mut l = Level::new(0, RECT { left: 0, top: 0, right: 200, bottom: 400 }, t);
        let v = l.view(1.0);
        assert_eq!((v.t, v.b, l.over(1.0)), (18.0, 382.0, 2979.0 - 364.0));
        assert_eq!((l.row_at(1.0, 50.0, 18.0), l.row_at(1.0, 50.0, 50.0), l.row_at(1.0, 50.0, 10.0), l.row_at(1.0, 50.0, 390.0)), (Some(0), Some(1), None, None));
        l.show(1.0, 99);
        assert_eq!(l.scroll, l.over(1.0));
        assert_eq!(l.cell(1.0, 99).map(|r| r.b), Some(382.0));
        l.show(1.0, 50);
        assert_eq!(l.cell(1.0, 50).map(|r| r.t), Some(18.0));
        l.show(1.0, 0);
        assert_eq!(l.scroll, 0.0);
        // One that fits has no ends to rest on, and nowhere to go.
        let mut s = Level::new(0, RECT { left: 0, top: 0, right: 200, bottom: 68 }, vec![0.0, 30.0, 60.0]);
        s.show(1.0, 1);
        assert_eq!((s.view(1.0).t, s.over(1.0), s.scroll, s.row_at(1.0, 9.0, 40.0)), (4.0, 0.0, 0.0, Some(1)));
    }
    #[test]
    fn they_stay_on_the_screen() {
        let k = RECT { left: 0, top: 0, right: 1000, bottom: 800 };
        let at = |r: RECT| (r.left, r.top);
        assert_eq!(at(hang((100, 100), (200, 300), k)), (100, 100));
        assert_eq!(at(hang((900, 700), (200, 300), k)), (700, 400));
        assert_eq!(at(hang((900, 200), (200, 700), k)), (700, 100));
        assert_eq!(at(hang((50, 50), (2000, 2000), k)), (0, 0));
        let row = RECT { left: 300, top: 500, right: 500, bottom: 530 };
        assert_eq!(at(beside(row, (200, 100), 3, 4, k)), (497, 496));
        assert_eq!(at(beside(row, (600, 400), 3, 4, k)), (0, 400));
        assert_eq!(at(beside(RECT { left: 700, right: 900, ..row }, (200, 100), 3, 4, k)), (503, 496));
    }
}
