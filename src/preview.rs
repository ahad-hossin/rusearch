//! A link's page, floating over the page it was on: look, then keep it or put it away.
//!
//! Three windows belong to the browser window: a veil that dims the page, a card
//! that is nothing but the link's page and grows out of the link, and beside it
//! a few buttons. The page has its full size from the start, so growing only
//! uncovers it and nothing is laid out twice.

use crate::app::{later, post, with, App};
use crate::draw::{self, Icon, Palette, Rect};
use crate::motion;
use crate::settings::{b, i, K};
use crate::win::{self, dpi};
use crate::{address, web};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const VEIL: PCWSTR = w!("RusearchVeil");
const CARD: PCWSTR = w!("RusearchPreview");
const TOOLS: PCWSTR = w!("RusearchPreviewTools");
/// The buttons, and the room round them.
const BUTTON: f32 = 30.0;
const ROOM: f32 = 4.0;

#[derive(Clone, Copy, PartialEq)]
enum Going { Out, Rest, Away, Kept }

pub struct Preview {
    pub parent: u32,
    pub tab: u32,
    win: isize,
    veil: isize,
    card: isize,
    tools: isize,
    ready: bool,
    /// The link, on the page behind.
    from: (f32, f32),
    going: Going,
    /// 0 is the link, 1 the card in its place; past that, on its way to be the whole page.
    f: f32,
    at: Option<std::time::Instant>,
    seen: bool,
    hot: Option<Button>,
    down: Option<Button>,
    tracking: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Button { Close, Split, Keep }

fn hw(h: isize) -> HWND { HWND(h as *mut _) }

impl Preview {
    fn z(&self) -> f32 { dpi(self.win) as f32 / 96.0 }
    fn buttons(&self) -> [(Button, Rect); 3] {
        let (s, m) = ((BUTTON * self.z()).round(), (ROOM * self.z()).round());
        let at = |n: f32| Rect::at(m, m + n * (s + (2.0 * self.z()).round()), s, s);
        [(Button::Close, at(0.0)), (Button::Keep, at(1.0)), (Button::Split, at(2.0))]
    }
}

/// Where the card rests over a pane.
fn rest(pane: Rect, z: f32) -> Rect {
    let (w, h) = ((pane.w() * i(K::PREVIEW_W) as f32 / 100.0).max(pane.w().min(320.0 * z)).round(), (pane.h() * i(K::PREVIEW_H) as f32 / 100.0).max(pane.h().min(240.0 * z)).round());
    Rect::at((pane.l + (pane.w() - w) / 2.0).round(), (pane.t + (pane.h() - h) / 2.0).round(), w, h)
}

/// What a page is told to listen for, or nothing.
pub fn script(pinned: bool) -> Option<String> {
    let how = crate::settings::s(K::PREVIEW);
    let key = match &*how { "alt" => "alt", "shift" => "shift", _ => "" };
    let plain = match &*how { "site" => "site", "all" => "all", "off" => "", _ if pinned && b(K::PREVIEW_PINS) => "site", _ => "" };
    if key.is_empty() && plain.is_empty() { return None; }
    Some(include_str!("../assets/scripts/preview.js").replace("(MODE)", &format!("({{ key: '{key}', plain: '{plain}' }})")))
}

/// Lean mode has Chromium say this is a tiny machine, and some sites would then send less of themselves.
pub const MEMORY: &str = "if('deviceMemory' in Navigator.prototype)Object.defineProperty(Navigator.prototype,'deviceMemory',{get:()=>8,configurable:true,enumerable:true})";

impl App {
    /// The preview over this tab, or the tab itself.
    pub fn over(&self, t: u32) -> u32 { self.previews.iter().find(|p| p.parent == t && matches!(p.going, Going::Out | Going::Rest)).map_or(t, |p| p.tab) }
    pub fn preview_parent(&self, t: u32) -> Option<u32> { self.previews.iter().find(|p| p.tab == t).map(|p| p.parent) }

    /// `x` and `y` are where the link was pressed, on the page.
    pub fn preview(&mut self, t: u32, url: &str, x: f32, y: f32) {
        if !address::is_http(url) { return; }
        // A link in a preview is followed there.
        if self.preview_parent(t).is_some() { return self.go(t, url); }
        let Some((h, private)) = self.tabs.get(&t).map(|t| (t.win, t.private)) else { return };
        if self.over(t) != t || !self.panes(h).0.contains(&t) || self.win(h).is_none_or(|w| w.page_full.is_some()) { return; }
        self.drop_previews(t);
        self.close_panel();
        let Some((veil, card, tools)) = make(h) else { return };
        let id = self.add(h, url, private, Some(t));
        for w in &mut self.wins { w.drop_tab(id) }
        self.previews.push(Preview { parent: t, tab: id, win: h, veil, card, tools, ready: false, from: (x, y), going: Going::Out, f: if motion::on() { 0.0 } else { 1.0 }, at: None, seen: false, hot: None, down: None, tracking: false });
        self.ensure(id);
        self.place_previews(h);
        self.preview_frame(id);
        later(move || unsafe { let _ = SetForegroundWindow(hw(card)); });
    }

    /// Puts the previews over their pages, or out of sight with them.
    pub fn place_previews(&mut self, h: isize) {
        for n in 0..self.previews.len() {
            if self.previews[n].win != h { continue; }
            let pane = self.pane_rect(h, self.previews[n].parent);
            let p = &mut self.previews[n];
            let (veil, card, tools, tab, z) = (hw(p.veil), hw(p.card), hw(p.tools), p.tab, p.z());
            let up = pane.is_some() && !unsafe { IsIconic(hw(h)).as_bool() };
            if let (Some((pane, round)), true) = (pane, up) {
                let mut o = POINT::default();
                unsafe { let _ = ClientToScreen(hw(h), &mut o); }
                let (ox, oy) = (o.x as f32, o.y as f32);
                let end = rest(pane, z);
                let (lw, lh) = (96.0 * z, 64.0 * z);
                let link = Rect::at((pane.l + p.from.0 - lw / 2.0).min(pane.r - lw).max(pane.l), (pane.t + p.from.1 - lh / 2.0).min(pane.b - lh).max(pane.t), lw, lh);
                let now = if p.f <= 1.0 { motion::lerp(link, end, motion::ease(p.f)) } else { motion::lerp(end, pane, motion::ease(p.f - 1.0)) };
                let r = now.offset(ox, oy).to_rect();
                let v = pane.offset(ox, oy).to_rect();
                let dim = i(K::PREVIEW_DIM) as f32 / 100.0 * if p.f <= 1.0 { p.f } else { 2.0 - p.f };
                unsafe {
                    let _ = SetLayeredWindowAttributes(veil, COLORREF(0), (dim.clamp(0.0, 1.0) * 255.0) as u8, LWA_ALPHA);
                    let _ = SetWindowPos(veil, None, v.left, v.top, v.right - v.left, v.bottom - v.top, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER);
                    web::round(veil, v.right - v.left, v.bottom - v.top, round as i32);
                    let (w, hh) = (r.right - r.left, r.bottom - r.top);
                    let _ = SetWindowPos(card, None, r.left, r.top, w, hh, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER);
                    // Windows 11 rounds it itself, and smoothly.
                    if !crisp(card) { web::round(card, w, hh, (10.0 * z) as i32) }
                }
                // Beside the card, level with its top; over its corner when there is no room.
                let b = p.buttons();
                let m = (ROOM * z).round();
                let (tw, th, gap) = (b[0].1.r + m, b[2].1.b + m, (8.0 * z).round());
                let x = if end.r + gap + tw <= pane.r { end.r + gap } else { end.r - gap - tw };
                let t = Rect::at(x, end.t + if x < end.r { gap } else { 0.0 }, tw, th).offset(ox, oy).to_rect();
                unsafe {
                    let _ = SetWindowPos(tools, None, t.left, t.top, t.right - t.left, t.bottom - t.top, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER);
                    if !crisp(tools) { web::round(tools, t.right - t.left, t.bottom - t.top, (9.0 * z) as i32) }
                }
                // Growing uncovers the page where it will be; becoming the whole page takes it along.
                let at = if p.f <= 1.0 { end } else { now }.offset(-now.l, -now.t);
                if let Some(v) = self.tabs.get_mut(&tab).and_then(|t| t.view.as_mut()) { v.place(at.to_rect(), 0); v.show(true) }
            } else if let Some(t) = self.tabs.get_mut(&tab) { if let Some(v) = &mut t.view { if v.shown { v.show(false); t.seen = crate::app::now() } } }
            let p = &mut self.previews[n];
            let ready = up && p.going == Going::Rest;
            if p.ready != ready {
                p.ready = ready;
                later(move || unsafe { let _ = ShowWindow(tools, if ready { SW_SHOWNOACTIVATE } else { SW_HIDE }); });
            }
            if p.seen != up {
                p.seen = up;
                later(move || unsafe { for w in [veil, card] { let _ = ShowWindow(w, if up { SW_SHOWNOACTIVATE } else { SW_HIDE }); } });
            }
        }
    }

    fn preview_frame(&mut self, tab: u32) {
        let Some(p) = self.previews.iter_mut().find(|p| p.tab == tab) else { return };
        let (h, card) = (p.win, p.card);
        let now = std::time::Instant::now();
        let dt = p.at.replace(now).map_or(0.0, |a| now.duration_since(a).as_secs_f32()).min(0.034);
        let on = motion::on();
        let step = |ms: f32| if on { dt / motion::secs(ms) } else { 1.0 };
        let done = match p.going {
            Going::Out => { p.f = (p.f + step(240.0)).min(1.0); p.f >= 1.0 }
            Going::Away => { p.f = (p.f - step(170.0)).max(0.0); p.f <= 0.0 }
            Going::Kept => { p.f = (p.f + step(200.0)).min(2.0); p.f >= 2.0 }
            Going::Rest => true,
        };
        if !done { unsafe { SetTimer(Some(hw(card)), 1, 8, None); } self.place_previews(h); return; }
        p.at = None;
        match p.going {
            Going::Away => { let parent = p.parent; self.drop_previews(tab); if self.active(h) == Some(parent) { if let Some(v) = self.view(parent) { v.focus() } } }
            Going::Kept => self.preview_kept(tab, None),
            _ => { p.going = Going::Rest; self.place_previews(h); if let Some(v) = self.view(tab) { v.focus() } }
        }
    }
    pub fn preview_close(&mut self, tab: u32) {
        let Some(p) = self.previews.iter_mut().find(|p| p.tab == tab || p.parent == tab) else { return };
        if p.going == Going::Away || p.going == Going::Kept { return; }
        p.going = Going::Away;
        let (tab, seen) = (p.tab, p.seen);
        if seen { self.preview_frame(tab) } else { self.drop_previews(tab) }
    }
    pub fn preview_keep(&mut self, tab: u32) {
        let Some(p) = self.previews.iter_mut().find(|p| p.tab == tab || p.parent == tab) else { return };
        if p.going == Going::Away || p.going == Going::Kept { return; }
        (p.going, p.f) = (Going::Kept, p.f.max(1.0));
        let tab = p.tab;
        self.preview_frame(tab)
    }
    pub fn preview_split(&mut self, tab: u32) {
        let Some((tab, parent)) = self.previews.iter().find(|p| p.tab == tab || p.parent == tab).map(|p| (p.tab, p.parent)) else { return };
        self.preview_kept(tab, Some(parent))
    }
    /// From now on it is a tab like any other, with the page it already has.
    fn preview_kept(&mut self, tab: u32, beside: Option<u32>) {
        let Some(n) = self.previews.iter().position(|p| p.tab == tab) else { return };
        let p = self.previews.remove(n);
        if let Some(v) = self.view(tab) { v.move_to(hw(p.win)) }
        later(move || gone(&[p.tools, p.card, p.veil]));
        if let Some(w) = self.win_mut(p.win) {
            let at = w.order.iter().position(|x| *x == p.parent).map_or(w.order.len(), |x| x + 1);
            w.order.insert(at, tab);
        }
        match beside { Some(o) => self.join(o, tab), None => self.activate(tab) }
        self.renew_scripts();
        self.dirty();
    }
    /// At once and for good: the previews over a tab, or this one.
    pub fn drop_previews(&mut self, t: u32) {
        while let Some(n) = self.previews.iter().position(|p| p.parent == t || p.tab == t) {
            let p = self.previews.remove(n);
            self.forget(p.tab);
            later(move || gone(&[p.tools, p.card, p.veil]));
        }
    }
    /// The window a tab's page lives in.
    pub fn home_of(&self, t: u32) -> isize { self.previews.iter().find(|p| p.tab == t).map(|p| p.card).or(self.tabs.get(&t).map(|t| t.win)).unwrap_or(0) }

    fn preview_at(&mut self, card: isize) -> Option<&mut Preview> { self.previews.iter_mut().find(|p| [p.card, p.veil, p.tools].contains(&card)) }
    fn preview_pointer(&mut self, card: isize, x: i32, y: i32, what: u32) {
        let Some(p) = self.preview_at(card) else { return };
        let hit = p.buttons().into_iter().find(|(_, r)| r.contains(x as f32, y as f32)).map(|(b, _)| b);
        let tab = p.tab;
        match what {
            WM_LBUTTONDOWN => p.down = hit,
            WM_LBUTTONUP => {
                let was = p.down.take();
                if was.is_some() && was == hit { return match hit { Some(Button::Close) => self.preview_close(tab), Some(Button::Keep) => self.preview_keep(tab), Some(Button::Split) => self.preview_split(tab), None => {} }; }
            }
            _ => {}
        }
        if p.hot != hit { p.hot = hit; win::invalidate(card) }
    }
}

fn gone(which: &[isize]) { for w in which { unsafe { let _ = DestroyWindow(hw(*w)); } } }

/// Windows 11's own corners, which are smooth. False where there are none.
pub(crate) fn crisp(h: HWND) -> bool {
    let round = DWMWCP_ROUND;
    unsafe { DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4) }.is_ok()
}

fn make(owner: isize) -> Option<(isize, isize, isize)> {
    static ONCE: std::sync::Once = std::sync::Once::new();
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        ONCE.call_once(|| {
            let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
            RegisterClassW(&WNDCLASSW { lpszClassName: VEIL, hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0), ..class });
            RegisterClassW(&WNDCLASSW { lpszClassName: CARD, style: CS_DROPSHADOW, ..class });
            RegisterClassW(&WNDCLASSW { lpszClassName: TOOLS, style: CS_DROPSHADOW, ..class });
        });
        let veil = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, VEIL, w!(""), WS_POPUP, 0, 0, 0, 0, Some(hw(owner)), None, Some(inst), None).ok()?;
        let _ = SetLayeredWindowAttributes(veil, COLORREF(0), 0, LWA_ALPHA);
        let Ok(card) = CreateWindowExW(WS_EX_TOOLWINDOW, CARD, w!(""), WS_POPUP | WS_CLIPCHILDREN, 0, 0, 0, 0, Some(veil), None, Some(inst), None) else { let _ = DestroyWindow(veil); return None };
        let Ok(tools) = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, TOOLS, w!(""), WS_POPUP, 0, 0, 0, 0, Some(card), None, Some(inst), None) else { let _ = DestroyWindow(veil); return None };
        Some((veil.0 as isize, card.0 as isize, tools.0 as isize))
    }
}

fn paint(h: isize) {
    let done = with(|a| {
        let Some(p) = a.previews.iter().find(|p| p.card == h || p.tools == h) else { return };
        let Some(t) = a.tabs.get(&p.tab) else { return };
        let pal = if t.private { Palette::private() } else { Palette::now() };
        let z = p.z();
        let mut r = RECT::default();
        unsafe { let _ = GetClientRect(hw(h), &mut r); }
        let all = Rect::from(r);
        draw::paint(hw(h), |c, _| {
            c.fill(all, pal.ground);
            if h == p.card { return; }
            for (b, r) in p.buttons() {
                let hot = p.hot == Some(b);
                if hot { c.round(r, 6.0 * z, pal.ink, 0.08) }
                let icon = match b { Button::Close => Icon::Close, Button::Split => Icon::Split, Button::Keep => Icon::Expand };
                c.icon(icon, r.center((16.0 * z).round(), (16.0 * z).round()), if hot { pal.ink } else { pal.muted }, 1.3 * z);
            }
        });
    });
    if done.is_none() { unsafe { let _ = ValidateRect(Some(hw(h)), None); } later(move || win::invalidate(h)); }
}

unsafe extern "system" fn proc(hwnd: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let h = hwnd.0 as isize;
    let zero = LRESULT(0);
    let mut name = [0u16; 24];
    let n = GetClassNameW(hwnd, &mut name) as usize;
    if m == WM_MOUSEACTIVATE && n != CARD.len() { return LRESULT(MA_NOACTIVATE as isize); }
    if n == VEIL.len() {
        return match m {
            WM_LBUTTONDOWN => { post(move |a| if let Some(t) = a.preview_at(h).map(|p| p.tab) { a.preview_close(t) }); zero }
            _ => DefWindowProcW(hwnd, m, wp, lp),
        };
    }
    match m {
        WM_PAINT => { paint(h); zero }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER => { let _ = KillTimer(Some(hwnd), 1); post(move |a| if let Some(t) = a.preview_at(h).map(|p| p.tab) { a.preview_frame(t) }); zero }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
            if with(|a| a.preview_at(h).is_some_and(|p| !std::mem::replace(&mut p.tracking, true))).unwrap_or(false) {
                let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 });
            }
            post(move |a| a.preview_pointer(h, x, y, m));
            zero
        }
        WM_MOUSELEAVE => { post(move |a| if let Some(p) = a.preview_at(h) { p.tracking = false; p.hot = None; win::invalidate(h) }); zero }
        WM_SETFOCUS => { post(move |a| if let Some(t) = a.preview_at(h).map(|p| p.tab) { if let Some(v) = a.view(t) { v.focus() } }); zero }
        // The window behind keeps the look of the one in use.
        WM_NCACTIVATE => { if let Some(o) = with(|a| a.preview_at(h).map(|p| p.win)).flatten() { SendMessageW(hw(o), WM_NCACTIVATE, Some(WPARAM(1)), None); } LRESULT(1) }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if wp.0 == VK_ESCAPE.0 as usize { post(move |a| if let Some(t) = a.preview_at(h).map(|p| p.tab) { a.preview_close(t) }); return zero; }
            if let Some(f) = web::key_action(wp.0 as u16) { crate::app::push(crate::app::Job::App(f)); return zero; }
            DefWindowProcW(hwnd, m, wp, lp)
        }
        WM_CLOSE => { post(move |a| if let Some(t) = a.preview_at(h).map(|p| p.tab) { a.preview_close(t) }); zero }
        _ => DefWindowProcW(hwnd, m, wp, lp),
    }
}
