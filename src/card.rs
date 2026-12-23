//! The profile card: who is browsing in this window, and who else could be.
//!
//! A small window of the browser window's own, drawn like the rest of it. What it
//! shows is gathered when it opens, so painting it never needs the app.

use crate::app::{later, post, with, App};
use crate::draw::{self, Align, Canvas, Icon, Palette, Rect, Style};
use crate::settings::{i, K};
use crate::win::{self, dpi, row, Hit, Item};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("RusearchCard");
const WIDE: f32 = 330.0;
const PAD: f32 = 8.0;
const HEAD: f32 = 58.0;
const ROW: f32 = 36.0;
/// More profiles than this scroll.
const MOST: usize = 10;
const COLOURS: [(&str, &str); 8] = [("Red", "#e5484d"), ("Orange", "#f76b15"), ("Yellow", "#f5b800"), ("Green", "#30a46c"),
    ("Teal", "#12a594"), ("Blue", "#3e63dd"), ("Purple", "#8e4ec6"), ("Pink", "#d6409f")];

#[derive(Clone, Copy, PartialEq, Debug)]
enum What { Pencil, Manage, Go(u32), Add }

struct Face { id: u32, name: String, colour: u32, picture: Option<Rc<draw::Bitmap>> }

struct Card { owner: isize, hwnd: isize, me: Face, others: Vec<Face>, hot: Option<What>, down: Option<What>, scroll: f32, tracking: bool }

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
    /// Whose card was put away last, and when.
    static SHUT: Cell<Option<(isize, Instant)>> = const { Cell::new(None) };
    /// The picture the toolbar is about to draw: getting it needs the app whole, drawing has it only to read.
    static SEEN: RefCell<Option<(u32, Option<Rc<draw::Bitmap>>)>> = const { RefCell::new(None) };
}

fn hw(h: isize) -> HWND { HWND(h as *mut _) }
fn size(z: f32) -> f32 { i(K::FONT_SZ) as f32 * z }
/// With the card, unless it is in use further up the stack.
fn card<R>(f: impl FnOnce(&mut Card) -> R) -> Option<R> { CARD.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.as_mut().map(f))) }

fn initial(name: &str) -> String { name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default() }
/// Black or white, whichever reads on the colour.
fn ink(c: u32) -> u32 {
    let p = |s: u32| ((c >> s) & 255) as f32;
    if 0.299 * p(16) + 0.587 * p(8) + 0.114 * p(0) > 150.0 { 0x111111 } else { 0xffffff }
}
/// A round picture, or the name's first letter on its colour.
pub fn avatar(c: &Canvas, r: Rect, name: &str, colour: u32, picture: Option<&draw::Bitmap>) {
    if let Some(p) = picture { return c.image_round(p, r); }
    c.round(r, r.w() / 2.0, colour, 1.0);
    c.letter(&initial(name), r, &Style { size: (r.h() * 0.52).round(), color: ink(colour), weight: 600, align: Align::Center, ellipsis: false });
}
/// Before a window is drawn: its profile's picture, kept for `face`.
pub fn see(a: &mut App, id: u32) { let p = a.space_picture(id); SEEN.set(Some((id, p))) }
/// A profile's avatar on the toolbar.
pub fn face(c: &Canvas, a: &App, id: u32, r: Rect) {
    let Some(s) = a.spaces.iter().find(|s| s.id == id) else { return };
    SEEN.with_borrow(|p| avatar(c, r, &s.name, a.space_colour(id), p.as_ref().filter(|p| p.0 == id).and_then(|p| p.1.as_deref())));
}

/// Where the arrow keys go next: from nowhere, down to the first profile and up to the last row.
fn next(all: &[What], hot: Option<What>, down: bool) -> What {
    let n = match hot.and_then(|h| all.iter().position(|w| *w == h)) {
        Some(n) => (n as isize + if down { 1 } else { -1 }).rem_euclid(all.len() as isize) as usize,
        None => if down { 2 } else { all.len() - 1 },
    };
    all[n]
}

impl Card {
    fn z(&self) -> f32 { dpi(self.owner) as f32 / 96.0 }
    fn over(&self) -> f32 { (ROW * self.z()).round() * self.others.len().saturating_sub(MOST) as f32 }
    /// All that can be pressed, from the top; the room the other profiles scroll in; how tall the card is.
    fn cells(&self, z: f32) -> (Vec<(What, Rect)>, Rect, f32) {
        let px = |v: f32| (v * z).round();
        let (pad, row, wide, b) = (px(PAD), px(ROW), px(WIDE), px(28.0));
        let top = Rect::at(pad, pad, wide - 2.0 * pad, px(HEAD));
        let head = top.b + px(4.0);
        let mw = draw::measure("Manage", &Style::new(size(z), 0)) + px(16.0);
        let mut v = vec![(What::Pencil, Rect::at(top.r - px(10.0) - b, top.t + ((top.h() - b) / 2.0).round(), b, b)),
            (What::Manage, Rect::at(top.r - px(4.0) - mw, head + ((row - px(24.0)) / 2.0).round(), mw, px(24.0)))];
        let list = Rect::at(pad, head + row, top.w(), row * self.others.len().min(MOST) as f32);
        let y = list.t - self.scroll.clamp(0.0, self.over());
        v.extend(self.others.iter().enumerate().map(|(n, f)| (What::Go(f.id), Rect::at(list.l, y + n as f32 * row, list.w(), row))));
        v.push((What::Add, Rect::at(list.l, list.b, list.w(), row)));
        (v, list, list.b + row + pad)
    }
    fn at(&self, x: f32, y: f32) -> Option<What> {
        let (cells, list, _) = self.cells(self.z());
        cells.into_iter().find(|(w, r)| r.contains(x, y) && (!matches!(w, What::Go(_)) || list.contains(x, y))).map(|(w, _)| w)
    }
    fn step(&mut self, down: bool) {
        let all: Vec<What> = [What::Pencil, What::Manage].into_iter().chain(self.others.iter().map(|f| What::Go(f.id))).chain([What::Add]).collect();
        let to = next(&all, self.hot, down);
        self.hot = Some(to);
        // Into sight.
        if let Some(n) = self.others.iter().position(|f| What::Go(f.id) == to) {
            let row = (ROW * self.z()).round();
            let (top, room) = (n as f32 * row, MOST as f32 * row);
            self.scroll = self.scroll.clamp((top + row - room).max(0.0), top);
        }
    }
}

/// Opens the card under the window's avatar.
pub fn toggle(a: &mut App, h: isize) {
    // The press that put it away is followed by this release.
    if SHUT.get().is_some_and(|(o, t)| o == h && t.elapsed().as_millis() < 300) { return; }
    let (Some(under), Some(space)) = (win::cell(a, h, Hit::Profile), a.win(h).map(|w| w.space)) else { return };
    let ids: Vec<(u32, String)> = a.spaces.iter().map(|s| (s.id, s.name.clone())).collect();
    let mut others: Vec<Face> = ids.into_iter().map(|(id, name)| Face { id, name, colour: a.space_colour(id), picture: a.space_picture(id) }).collect();
    let Some(n) = others.iter().position(|f| f.id == space) else { return };
    let me = others.remove(n);
    close();
    crate::menu::close();
    let Some(hwnd) = make(h) else { return };
    let card = Card { owner: h, hwnd, me, others, hot: None, down: None, scroll: 0.0, tracking: false };
    let z = card.z();
    let (wide, tall, gap) = ((WIDE * z).round() as i32, card.cells(z).2 as i32, (4.0 * z) as i32);
    let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { let _ = GetMonitorInfoW(MonitorFromRect(&under, MONITOR_DEFAULTTONEAREST), &mut m); }
    let k = m.rcWork;
    let x = (under.right - wide).min(k.right - wide - gap).max(k.left + gap);
    let y = if under.bottom + gap + tall <= k.bottom { under.bottom + gap } else { (under.top - gap - tall).max(k.top) };
    CARD.set(Some(card));
    later(move || unsafe {
        let _ = SetWindowPos(hw(hwnd), None, x, y, wide, tall, SWP_NOZORDER | SWP_NOACTIVATE);
        // Windows 11 rounds it itself, and smoothly; the line round it is ours.
        let (round, none) = (DWMWCP_ROUND, DWMWA_COLOR_NONE);
        if DwmSetWindowAttribute(hw(hwnd), DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4).is_err() { crate::web::round(hw(hwnd), wide, tall, (8.0 * z) as i32) }
        let _ = DwmSetWindowAttribute(hw(hwnd), DWMWA_BORDER_COLOR, &none as *const _ as _, 4);
        let _ = ShowWindow(hw(hwnd), SW_SHOW);
        let _ = SetForegroundWindow(hw(hwnd));
    });
}

/// Puts the card away, if it is out.
pub fn close() { shut(None) }
fn shut(only: Option<isize>) {
    let Some(c) = CARD.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.take_if(|c| only.is_none_or(|h| h == c.hwnd)))) else { return };
    SHUT.set(Some((c.owner, Instant::now())));
    later(move || unsafe { let _ = DestroyWindow(hw(c.hwnd)); });
}

fn act(what: What) {
    let Some((h, me, at)) = card(|c| {
        let r = c.cells(c.z()).0.into_iter().find(|(w, _)| *w == what)?.1;
        let mut p = POINT { x: r.l as i32, y: r.b as i32 };
        unsafe { let _ = ClientToScreen(hw(c.hwnd), &mut p); let _ = ScreenToClient(hw(c.owner), &mut p); }
        Some((c.owner, c.me.id, (p.x, p.y)))
    }).flatten() else { return };
    // First away, which gives the window back the keyboard: what follows goes to the window in front.
    close();
    later(move || match what {
        What::Go(id) => post(move |a| if a.front() == Some(h) { a.go_space(id) }),
        What::Add => post(move |a| if a.front() == Some(h) { a.new_profile() }),
        What::Pencil => if let Some(items) = with(|a| actions(a, h, me)) { win::menu(h, items, Some(at)) },
        What::Manage => if let Some(items) = with(|a| manage(a, h)) { win::menu(h, items, Some(at)) },
    });
}

fn shown(a: &App) { for w in &a.wins { win::invalidate(w.id) } }
/// What can be done to a profile. Dialogs wait until the app is free.
fn actions(a: &App, h: isize, id: u32) -> Vec<Item> {
    let Some(s) = a.spaces.iter().find(|s| s.id == id) else { return vec![] };
    let mut colours: Vec<Item> = COLOURS.iter().map(|(n, c)| Item::Dot(crate::settings::parse_color(c).unwrap_or(0), n.to_string(), Box::new(move |a: &mut App| { a.set_space_colour(id, c); shown(a) }))).collect();
    colours.extend([Item::Line, row("Automatic", move |a| { a.set_space_colour(id, ""); shown(a) })]);
    let mut v = vec![row("Rename…", move |a| a.rename_space(id)), Item::Sub("Colour".into(), colours),
        row("Picture…", move |_| later(move || if let Some(p) = win::pick(h, false, Some(("Pictures", "*.png;*.jpg;*.jpeg;*.bmp;*.gif"))) { post(move |a| { a.set_space_picture(id, Some(Path::new(&p))); shown(a) }) })),
        row("Remove picture", move |a| { a.set_space_picture(id, None); shown(a) })];
    if s.profile.is_empty() && a.spaces[0].id != id {
        let ask = format!("Give {} its own sign-ins, bookmarks and history?\n\nIt starts empty and signed out. Nothing is deleted.", s.name);
        v.push(row("Give it its own sign-ins, bookmarks and history", move |_| later(move || if win::confirm(h, &ask) { post(move |a| a.own_profile(id)) })));
    }
    if let Some(ask) = a.removal_text(id) {
        v.extend([Item::Line, row("Remove profile…", move |_| later(move || if win::confirm(h, &ask) { post(move |a| a.remove_profile(id)) }))]);
    }
    v
}
fn manage(a: &App, h: isize) -> Vec<Item> {
    let name = |t: &str| t.chars().take(60).map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().replace('&', "&&");
    a.spaces.iter().map(|s| Item::Sub(name(&s.name), actions(a, h, s.id))).chain([Item::Line, row("Add profile", |a| a.new_profile())]).collect()
}

fn make(owner: isize) -> Option<isize> {
    static ONCE: std::sync::Once = std::sync::Once::new();
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        ONCE.call_once(|| { RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), lpszClassName: CLASS, style: CS_DROPSHADOW, ..Default::default() }); });
        Some(CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!(""), WS_POPUP, 0, 0, 0, 0, Some(hw(owner)), None, Some(inst), None).ok()?.0 as isize)
    }
}

fn paint(h: isize) {
    let done = card(|k| {
        if k.hwnd != h { return false; }
        let (p, z) = (Palette::now(), k.z());
        let px = |v: f32| (v * z).round();
        let text = Style::new(size(z), p.ink);
        let bold = text.weight(600);
        let (cells, list, tall) = k.cells(z);
        let all = Rect::at(0.0, 0.0, px(WIDE), tall);
        let top = Rect::at(px(PAD), px(PAD), all.w() - 2.0 * px(PAD), px(HEAD));
        // The picture at the start of a row, and where the words begin.
        let lead = |r: Rect, d: f32| Rect::at(r.l + px(12.0), r.t + ((r.h() - d) / 2.0).round(), d, d);
        draw::paint(hw(h), |c, _| {
            c.fill(all, p.ground);
            c.stroke_round(all, px(8.0), draw::mix(p.ground, p.ink, 0.16), 1.0, z.round().max(1.0));
            c.round(top, px(10.0), draw::mix(p.ground, p.ink, 0.07), 1.0);
            c.text("Profiles", Rect { l: top.l + px(12.0), t: top.b + px(4.0), r: all.r / 2.0, b: list.t }, &bold);
            for (what, r) in &cells {
                let hot = k.hot == Some(*what);
                let lit = if hot { p.ink } else { p.muted };
                let row = |f: &dyn Fn(Rect), name: &str| {
                    if hot { c.round(r.inset2(0.0, z.round()), px(8.0), p.ink, 0.07) }
                    let g = lead(*r, px(18.0));
                    f(g);
                    c.text(name, Rect { l: g.r + px(12.0), r: r.r - px(12.0), ..*r }, &text);
                };
                match what {
                    What::Pencil => {
                        if hot { c.round(*r, px(6.0), p.ink, 0.09) }
                        c.icon(Icon::Pencil, r.center(px(16.0), px(16.0)), lit, 1.3 * z);
                        let g = lead(top, px(34.0));
                        avatar(c, g, &k.me.name, k.me.colour, k.me.picture.as_deref());
                        c.text(&k.me.name, Rect { l: g.r + px(12.0), r: r.l - px(8.0), ..top }, &bold);
                    }
                    What::Manage => {
                        if hot { c.round(*r, px(6.0), p.accent, 0.14) }
                        c.text("Manage", *r, &Style { color: p.accent, ..text }.align(Align::Center));
                    }
                    What::Go(id) => if let Some(f) = k.others.iter().find(|f| f.id == *id) {
                        c.clip(list, || row(&|g| avatar(c, g, &f.name, f.colour, f.picture.as_deref()), &f.name))
                    }
                    What::Add => row(&|g| c.icon(Icon::PersonPlus, g, lit, 1.3 * z), "Add profile"),
                }
            }
        });
        true
    });
    if done != Some(true) { unsafe { let _ = ValidateRect(Some(hw(h)), None); } }
}

unsafe extern "system" fn proc(hwnd: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let h = hwnd.0 as isize;
    let zero = LRESULT(0);
    match m {
        WM_PAINT => { paint(h); zero }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let (x, y) = (lp.0 as i16 as f32, (lp.0 >> 16) as i16 as f32);
            let mut run = None;
            let fresh = card(|c| {
                let hit = c.at(x, y);
                match m { WM_LBUTTONDOWN => c.down = hit, WM_LBUTTONUP => if c.down.take() == hit { run = hit }, _ => {} }
                if c.hot != hit { c.hot = hit; win::invalidate(h) }
                !std::mem::replace(&mut c.tracking, true)
            });
            if fresh == Some(true) { let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 }); }
            if let Some(w) = run { act(w) }
            zero
        }
        WM_MOUSELEAVE => { card(|c| { c.tracking = false; c.hot = None; win::invalidate(h) }); zero }
        WM_MOUSEWHEEL => {
            let by = (wp.0 >> 16) as i16 as f32 / 120.0;
            card(|c| { c.scroll = (c.scroll - by * (ROW * c.z()).round()).clamp(0.0, c.over()); c.hot = None; win::invalidate(h) });
            zero
        }
        WM_KEYDOWN => match VIRTUAL_KEY(wp.0 as u16) {
            VK_ESCAPE => { close(); zero }
            k @ (VK_UP | VK_DOWN) => { card(|c| c.step(k == VK_DOWN)); win::invalidate(h); zero }
            VK_RETURN => { if let Some(w) = card(|c| c.hot).flatten() { act(w) } zero }
            _ => DefWindowProcW(hwnd, m, wp, lp),
        },
        WM_ACTIVATE if wp.0 & 0xffff == 0 => { shut(Some(h)); zero }
        // The window behind keeps the look of the one in use.
        WM_NCACTIVATE => { if let Some(o) = card(|c| c.owner) { SendMessageW(hw(o), WM_NCACTIVATE, Some(WPARAM(1)), None); } LRESULT(1) }
        WM_CLOSE => { shut(Some(h)); zero }
        _ => DefWindowProcW(hwnd, m, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_read_on_their_colour() {
        assert_eq!(ink(0xffffff), 0x111111);
        assert_eq!(ink(0xf5b800), 0x111111);
        assert_eq!(ink(0x000000), 0xffffff);
        assert_eq!(ink(0x3e63dd), 0xffffff);
        assert_eq!(initial("  work"), "W");
        assert_eq!(initial("💼 étude"), "É");
        assert_eq!(initial("…"), "");
    }
    #[test]
    fn arrows_walk_the_rows() {
        let all = [What::Pencil, What::Manage, What::Go(2), What::Go(3), What::Add];
        assert_eq!(next(&all, None, true), What::Go(2));
        assert_eq!(next(&all, None, false), What::Add);
        assert_eq!(next(&all, Some(What::Go(3)), true), What::Add);
        assert_eq!(next(&all, Some(What::Add), true), What::Pencil);
        assert_eq!(next(&all, Some(What::Pencil), false), What::Add);
        // Alone, there is still a row to land on.
        assert_eq!(next(&[What::Pencil, What::Manage, What::Add], None, true), What::Add);
        // A profile that went away while the card was open.
        assert_eq!(next(&all, Some(What::Go(9)), true), What::Go(2));
    }
}

// ======== STAND-INS, to be deleted at the merge: the real ones live in app.rs ========
thread_local! { static STAND: RefCell<std::collections::HashMap<u32, (String, Option<Option<Rc<draw::Bitmap>>>)>> = RefCell::default(); }
impl App {
    pub fn space_colour(&self, id: u32) -> u32 {
        STAND.with_borrow(|s| s.get(&id).and_then(|x| crate::settings::parse_color(&x.0))).or_else(|| crate::settings::parse_color(COLOURS[id as usize % 8].1)).unwrap_or(0)
    }
    /// Until the real one: avatars\<id>.png in the data folder, or what was picked since the start.
    pub fn space_picture(&mut self, id: u32) -> Option<Rc<draw::Bitmap>> {
        let file = self.data.join("avatars").join(format!("{id}.png"));
        STAND.with_borrow_mut(|s| s.entry(id).or_default().1.get_or_insert_with(|| draw::Bitmap::from_file(&file.to_string_lossy(), 96).map(Rc::new)).clone())
    }
    pub fn set_space_colour(&mut self, id: u32, colour: &str) { STAND.with_borrow_mut(|s| s.entry(id).or_default().0 = colour.into()) }
    pub fn set_space_picture(&mut self, id: u32, file: Option<&Path>) {
        let pic = file.and_then(|f| draw::Bitmap::from_file(&f.to_string_lossy(), 96)).map(Rc::new);
        STAND.with_borrow_mut(|s| s.entry(id).or_default().1 = Some(pic))
    }
    pub fn new_profile(&mut self) { self.run(crate::keys::Cmd::NewSpace) }
    pub fn own_profile(&mut self, id: u32) { if self.spaces.iter().any(|s| s.id == id && s.profile.is_empty()) { self.space_profile(id) } }
    pub fn remove_profile(&mut self, id: u32) { self.delete_space(id) }
    pub fn removal_text(&self, id: u32) -> Option<String> {
        self.spaces.iter().skip(1).find(|s| s.id == id).map(|s| format!("Remove {} and close its tabs?", s.name))
    }
}
