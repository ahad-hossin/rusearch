//! The window: where everything goes, drawing it, and the mouse.
//!
//! One pass lays out a list of cells; painting walks it forwards and hit
//! testing backwards, so what you see is always what you can click.

use crate::app::{self, later, post, with, App, Tab};
use crate::draw::{self, Align, Canvas, Icon, Palette, Rect, Style};
use crate::keys::Cmd;
use crate::panel::Mode;
use crate::settings::{self, b, i, is, s, K};
use crate::motion::{self, Motion};
use crate::{address, bookmarks, store, web};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("Rusearch");
/// The window's timer while something on it moves.
const FRAME: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Frame, Tab(u32), CloseTab(u32), Sound(u32), NewTab, Run(Cmd), Address, Min, Max, Close, Space(u32), SideEdge, Divider(usize), Strip, Site(usize), Field(u32), Runtime,
    Marks, Mark(usize), MarkFolder(usize), MarkMore,
    /// An extension, by its place among its profile's.
    Ext(usize), Puzzle,
    Profile,
}

pub struct Win {
    pub id: isize,
    pub order: Vec<u32>,
    pub active: HashMap<u32, u32>,
    pub splits: Vec<(Vec<u32>, Vec<f32>)>,
    pub space: u32,
    pub used: u64,
    pub popup: bool,
    pub folded: bool,
    /// The hidden column, out while the pointer is on it.
    pub peek: bool,
    pub reveal: bool,
    pub scroll: f32,
    pub full: bool,
    pub page_full: Option<u32>,
    pub hover: Option<Hit>,
    press: Option<(Hit, i32, i32)>,
    drag: Option<u32>,
    before_full: Option<(isize, WINDOWPLACEMENT)>,
    tracking: bool,
    pub motion: Motion,
}

impl Win {
    pub fn drop_tab(&mut self, t: u32) { self.order.retain(|x| *x != t); self.active.retain(|_, x| *x != t); self.unsplit(t); }
    pub fn unsplit(&mut self, t: u32) {
        for (s, r) in &mut self.splits {
            if let Some(p) = s.iter().position(|x| *x == t) { s.remove(p); r.remove(p); let sum: f32 = r.iter().sum(); if sum > 0.0 { r.iter_mut().for_each(|x| *x /= sum) } }
        }
        self.splits.retain(|(s, _)| s.len() > 1);
    }
}

#[derive(Default)]
struct Layout { cells: Vec<(Hit, Rect)>, column: Rect, bar: Rect, marks: Rect, page: Rect, panes: Vec<(u32, Rect)>, list: Rect, list_h: f32, top: bool, narrow: bool, round: f32 }

thread_local! {
    static USED: Cell<u64> = const { Cell::new(0) };
    static WIDE: RefCell<((String, u32, u32), HashMap<String, f32>)> = RefCell::default();
}
/// How wide a name on the bookmark bar is, remembered: the layout is made again at every move of the pointer.
fn label_w(text: &str, size: f32, dpi: u32) -> f32 {
    // More than this never shows.
    let text = &text[..text.char_indices().nth(64).map_or(text.len(), |(i, _)| i)];
    WIDE.with_borrow_mut(|(key, known)| {
        let font = s(K::FONT);
        if key.0 != *font || key.1 != size.to_bits() || key.2 != dpi || known.len() > 2000 { known.clear(); *key = (font.to_string(), size.to_bits(), dpi); }
        if let Some(w) = known.get(text) { return *w; }
        let w = draw::measure(text, &Style::new(size, 0));
        known.insert(text.into(), w);
        w
    })
}
fn tick() -> u64 { USED.with(|u| { u.set(u.get() + 1); u.get() }) }
fn hw(h: isize) -> HWND { HWND(h as *mut _) }
pub fn dpi(h: isize) -> u32 { match unsafe { GetDpiForWindow(hw(h)) } { 0 => 96, d => d } }
fn client(h: isize) -> Rect { let mut r = RECT::default(); unsafe { let _ = GetClientRect(hw(h), &mut r); } Rect::new(0.0, 0.0, r.right as f32, r.bottom as f32) }

fn layout(a: &App, w: &Win) -> Layout {
    let z = dpi(w.id) as f32 / 96.0;
    let px = |k: K| (i(k) as f32 * z).round();
    let whole = client(w.id);
    let mut l = Layout { top: is(K::TABS_AT, "top"), ..Default::default() };
    let mut page = whole;
    if w.page_full.is_some() {
        l.page = whole;
        l.panes = vec![(w.page_full.unwrap_or(0), whole)];
        return l;
    }
    let right = is(K::TABS_AT, "right");
    let hidden = (w.folded || w.full || b(K::AUTOHIDE)) && !w.popup;
    let bar_on = (b(K::TOOLBAR) || w.popup) && !w.full;
    let bar_h = px(K::BAR_H);
    let (cw, ch) = ((42.0 * z).round(), bar_h.min((36.0 * z).round()));
    // How far out the column is: all the way or not at all, but for a moment in between.
    let f = if w.popup { 1.0 } else { let to = if hidden && !w.peek { 0.0 } else { 1.0 }; if motion::on() { w.motion.side.unwrap_or(to) } else { to } };
    let out = !w.popup && (hidden || f < 1.0) && f > 0.0;
    let strip = (4.0 * z).round();
    // On the move, or out for a moment, the column slides the page aside instead of making it lay itself out again.
    let mut aside = 0.0;
    let caption = |l: &mut Layout, r: Rect| {
        for (n, x) in [Hit::Min, Hit::Max, Hit::Close].into_iter().enumerate() { l.cells.push((x, Rect::at(r.r - cw * (3 - n) as f32, r.t, cw, ch))); }
    };
    let row = a.row(w);
    let pins: Vec<u32> = row.iter().copied().filter(|t| a.tabs[t].pinned).collect();
    let rest: Vec<u32> = row.iter().copied().filter(|t| !a.tabs[t].pinned).collect();
    let btn = (28.0 * z).round().min(bar_h);
    // The first hides the column. Not where there is none, or where it hides by itself.
    let nav = [Hit::Run(Cmd::ToggleColumn), Hit::Run(Cmd::Back), Hit::Run(Cmd::Forward), Hit::Run(Cmd::Reload)];
    let nav = &nav[usize::from(l.top || w.popup || w.full || b(K::AUTOHIDE))..];
    let nav_w = btn * nav.len() as f32;

    let nav_here = bar_on && !hidden && !w.popup && !l.top && !right && !b(K::COMPACT) && px(K::SIDE_W) > nav_w + 16.0 * z;

    if !w.popup {
        if f <= 0.0 {
            let r = if l.top { page.t += strip; Rect { b: strip, ..whole } } else if right { page.r -= strip; Rect { l: whole.r - strip, ..whole } } else { page.l += strip; Rect { r: strip, ..whole } };
            l.cells.push((Hit::Strip, r));
        } else if l.top {
            let col = Rect { b: bar_h, ..whole };
            l.column = col;
            l.cells.push((Hit::Frame, col));
            let mut x = col.l + 6.0 * z;
            let cy = |h: f32| col.t + (bar_h - h) / 2.0;
            if !bar_on { for n in nav.iter().copied() { l.cells.push((n, Rect::at(x, cy(btn), btn, btn))); x += btn } x += 4.0 * z; }
            let foot: Vec<Hit> = if b(K::FOOT) { [Cmd::Downloads, Cmd::Settings].map(Hit::Run).to_vec() } else { vec![] };
            let mut end = col.r - cw * 3.0 - 6.0 * z;
            for f in foot.into_iter().rev() { end -= btn; l.cells.push((f, Rect::at(end, cy(btn), btn, btn))); }
            if a.spaces.len() > 1 { for s in a.spaces.iter().rev() { end -= 18.0 * z; l.cells.push((Hit::Space(s.id), Rect::at(end, cy(btn), 18.0 * z, btn))); } }
            end -= btn + 6.0 * z;
            let th = (bar_h - 10.0 * z).min(px(K::ROW_H));
            for t in &pins { l.cells.push((Hit::Tab(*t), Rect::at(x, cy(th), th + 4.0 * z, th))); x += th + 8.0 * z; }
            let gap = 3.0 * z;
            let each = if rest.is_empty() { 0.0 } else { ((end - x) / rest.len() as f32 - gap).clamp(28.0 * z, px(K::TOPTAB_W)).floor() };
            l.list = Rect { l: x, t: col.t, r: end, b: col.b };
            l.list_h = (each + gap) * rest.len() as f32;
            let over = (l.list_h - l.list.w()).max(0.0);
            let mut x = x - w.scroll.clamp(0.0, over);
            for t in &rest { tab_cells(&mut l, a, w, *t, Rect::at(x, cy(th), each, th), z); x += each + gap; }
            if b(K::NEWTAB_BTN) { l.cells.push((Hit::NewTab, Rect::at(x.min(end), cy(btn), btn, btn))); }
            caption(&mut l, col);
            aside = if out { (bar_h * f).max(strip) } else { bar_h };
            page.t += aside;
            slid(&mut l, 0.0, -bar_h * (1.0 - f));
        } else {
            l.narrow = b(K::COMPACT);
            let width = if l.narrow { (56.0 * z).round() } else { px(K::SIDE_W).min(whole.w() * 0.7) };
            let col = if right { Rect { l: whole.r - width, ..whole } } else { Rect { r: whole.l + width, ..whole } };
            l.column = col;
            l.cells.push((Hit::Frame, col));
            let m = (8.0 * z).round();
            let caption_here = !l.narrow && (!bar_on || right);
            let mut y = col.t + if caption_here || !l.narrow { bar_h } else { m };
            if !bar_on {
                let r = Rect::at(col.l + 6.0 * z, col.t + (bar_h - btn) / 2.0, btn, btn);
                if l.narrow { for (n, x) in nav.iter().copied().enumerate() { l.cells.push((x, Rect::at(col.l + (width - btn) / 2.0, col.t + m + n as f32 * btn, btn, btn))); } y = col.t + m * 2.0 + nav_w; }
                else if width > cw * 3.0 + btn * 3.0 + 8.0 * z { for (n, x) in nav.iter().copied().skip(if width > cw * 3.0 + nav_w + 8.0 * z { 0 } else { nav.len() - 3 }).enumerate() { l.cells.push((x, r.offset(n as f32 * btn, 0.0))); } }
            }
            if caption_here { caption(&mut l, col) }
            // In the space over the tabs, which would otherwise be empty.
            else if nav_here { for (n, x) in nav.iter().copied().enumerate() { l.cells.push((x, Rect::at(col.l + m + n as f32 * btn, col.t + ((bar_h - btn) / 2.0).round(), btn, btn))) } }
            let gap = (6.0 * z).round();
            if !pins.is_empty() {
                let ph = px(K::PIN_H);
                let inner = width - m * 2.0;
                let per = (((inner + gap) / (ph + gap)).floor() as usize).max(1);
                let pw = if l.narrow { inner } else { (inner - gap * (per - 1) as f32) / per as f32 };
                let pw = pw.min(ph * 1.6);
                for (n, t) in pins.iter().enumerate() { l.cells.push((Hit::Tab(*t), Rect::at(col.l + m + (n % per) as f32 * (pw + gap), y + (n / per) as f32 * (ph + gap), pw, ph))); }
                y += ((pins.len() - 1) / per + 1) as f32 * (ph + gap) + 4.0 * z;
            }
            let mut bottom = col.b - m;
            if b(K::FOOT) {
                let foot: &[Cmd] = if l.narrow { &[Cmd::Settings] } else { &[Cmd::Settings, Cmd::Downloads] };
                bottom -= btn;
                for (n, c) in foot.iter().enumerate() { l.cells.push((Hit::Run(*c), Rect::at(if l.narrow { col.l + (width - btn) / 2.0 } else { col.l + m + n as f32 * btn }, bottom, btn, btn))); }
            }
            if a.spaces.len() > 1 {
                let d = 18.0 * z;
                if l.narrow || !b(K::FOOT) || width < m * 2.0 + btn * 2.0 + d * a.spaces.len() as f32 {
                    bottom -= d;
                    let total = d * a.spaces.len() as f32;
                    for (n, s) in a.spaces.iter().enumerate() { l.cells.push((Hit::Space(s.id), Rect::at(col.l + (width - total) / 2.0 + n as f32 * d, bottom, d, d))); }
                } else {
                    let n0 = a.spaces.len() as f32;
                    for (n, s) in a.spaces.iter().enumerate() { l.cells.push((Hit::Space(s.id), Rect::at(col.r - m - d * (n0 - n as f32), bottom, d, btn))); }
                }
            }
            let rh = px(K::ROW_H);
            let rg = (2.0 * z).round();
            l.list = Rect { l: col.l, t: y, r: col.r, b: (bottom - 4.0 * z).max(y) };
            let extra = if b(K::NEWTAB_BTN) { 1 } else { 0 };
            l.list_h = (rest.len() + extra) as f32 * (rh + rg);
            let mut y = y - w.scroll.clamp(0.0, (l.list_h - l.list.h()).max(0.0));
            for t in &rest { tab_cells(&mut l, a, w, *t, Rect { l: col.l + m, t: y, r: col.r - m, b: y + rh }, z); y += rh + rg; }
            if extra > 0 { l.cells.push((Hit::NewTab, Rect { l: col.l + m, t: y, r: col.r - m, b: y + rh })); }
            let e = 3.0 * z;
            if !l.narrow { l.cells.push((Hit::SideEdge, if right { Rect { r: col.l + e, ..col } } else { Rect { l: col.r - e, ..col } })); }
            aside = if out { (width * f).max(strip) } else { width };
            if right { page.r -= aside } else { page.l += aside }
            slid(&mut l, if right { width } else { -width } * (1.0 - f), 0.0);
        }
    }
    // The room at the card's sides. What is over the card starts and ends where it does.
    let card = b(K::CARD) && !w.popup && !w.full;
    let g = if card { px(K::CARD_GAP) } else if w.popup { 6.0 * z } else { 0.0 };
    // The strip a hidden column leaves is part of that room, not more of it.
    let rest = (g - strip).max(0.0);
    let aside_tabs = !l.top && !w.popup;
    let left = if aside_tabs && !right { rest * (1.0 - f) } else { g };
    let side = if aside_tabs && right { rest * (1.0 - f) } else { g };
    if bar_on {
        let bar = Rect { b: page.t + bar_h, ..page };
        l.bar = bar;
        l.cells.push((Hit::Frame, bar));
        let mut end = bar.r - side;
        if l.top && !hidden || right && !l.narrow && !hidden { } else { caption(&mut l, bar); end = bar.r - cw * 3.0 - 10.0 * z; }
        let y = bar.t + (bar_h - btn) / 2.0;
        let mut x = bar.l + left;
        if !nav_here { for n in nav.iter().copied() { l.cells.push((n, Rect::at(x, y, btn, btn))); x += btn } x += 4.0 * z }
        let ah = (bar_h - 8.0 * z).min(30.0 * z).round();
        // Extensions' icons, the puzzle and the avatar follow the field: as many icons as leave it room, and the menu has them all.
        let exts = a.exts_of(w.id);
        let icons: Vec<usize> = exts.unwrap_or_default().iter().enumerate().filter(|(_, e)| e.enabled && !a.state.ext_hidden.contains(&e.id)).map(|(n, _)| n).collect();
        let free = if b(K::ADDRESS_MID) { 0.0 } else { 48.0 * z };
        let face = usize::from(!w.popup && end - free - x > btn + 120.0 * z);
        let spare = ((end - free - x - 200.0 * z) / btn).floor() - face as f32;
        let cells = if exts.is_none() || spare < 1.0 { 0 } else { icons.len().min(spare as usize - 1) + 1 };
        let tools = if cells + face > 0 { (cells + face) as f32 * btn + 4.0 * z } else { 0.0 };
        let field = Rect { l: x, t: bar.t + ((bar_h - ah) / 2.0).round(), r: end - tools, b: bar.t + ((bar_h - ah) / 2.0).round() + ah };
        // What is left beside it is for moving the window by.
        let field = if b(K::ADDRESS_MID) {
            let wide = field.w().min(620.0 * z);
            let mid = ((bar.l + bar.r - wide) / 2.0).min(field.r - wide).max(field.l).round();
            Rect { l: mid, r: mid + wide, ..field }
        } else { Rect { r: field.r - (48.0 * z).min((field.w() - 120.0 * z).max(0.0)), ..field } };
        l.cells.push((Hit::Address, field));
        let tx = if b(K::ADDRESS_MID) { end - tools } else { field.r } + 4.0 * z;
        for n in 0..cells { l.cells.push((icons.get(n).filter(|_| n + 1 < cells).map_or(Hit::Puzzle, |i| Hit::Ext(*i)), Rect::at(tx + n as f32 * btn, y, btn, btn))); }
        if face > 0 { l.cells.push((Hit::Profile, Rect::at(tx + cells as f32 * btn, y, btn, btn))); }
        let small = ah - 4.0 * z;
        if !w.popup && field.w() > small * 5.0 { for (n, c) in [Cmd::Bookmark, Cmd::ShieldSite].into_iter().enumerate() { l.cells.push((Hit::Run(c), Rect::at(field.r - 2.0 * z - small * (n + 1) as f32, field.t + 2.0 * z, small, small))); } }
        page.t += bar_h;
    }
    let (tops, folders) = if b(K::MARKS) && !w.popup && !w.full { bookmarks::bar(&a.own_in(w.id).bookmarks.list) } else { Default::default() };
    if !tops.is_empty() || !folders.is_empty() {
        let row = Rect { b: page.t + (28.0 * z).round(), ..page };
        l.marks = row;
        l.cells.push((Hit::Frame, row));
        let (ch, size) = ((22.0 * z).round(), i(K::FONT_SZ) as f32 * z);
        let y = row.t + ((row.h() - ch) / 2.0).round();
        let more = ch + 2.0 * z;
        let mut x = row.l + left;
        l.cells.push((Hit::Marks, Rect::at(x, y, more, ch)));
        x += more + 9.0 * z;
        let room = row.r - side - x;
        let names = tops.iter().map(|n| (Hit::Mark(*n), &*a.own_in(w.id).bookmarks.list[*n].title)).chain(folders.iter().enumerate().map(|(n, f)| (Hit::MarkFolder(n), &**f)));
        // Measured only until the row is full.
        let (mut all, mut sum) = (vec![], 0.0);
        for (hit, name) in names {
            if sum > room { break; }
            let wide = (label_w(name, size, dpi(w.id)).min(140.0 * z) + 40.0 * z).round();
            sum += wide;
            all.push((hit, wide));
        }
        let n = bookmarks::fit(&all.iter().map(|x| x.1).collect::<Vec<_>>(), room, more);
        for (hit, wide) in &all[..n] { l.cells.push((*hit, Rect::at(x, y, wide - 2.0 * z, ch))); x += wide; }
        if n < tops.len() + folders.len() && room >= more { l.cells.push((Hit::MarkMore, Rect::at(x, y, more, ch))); }
        page.t = row.b;
    }
    if card {
        page = Rect { l: page.l + left, t: page.t + if l.bar.is_empty() && l.marks.is_empty() && !(l.top && f >= 1.0) { if l.top { rest } else { g } } else { 0.0 }, r: page.r - side, b: page.b - g };
        l.round = px(K::CARD_R);
    }
    if out {
        let by = aside - strip;
        if l.top { page.b += by } else if right { page.l -= by } else { page.r += by }
    }
    l.page = page;
    let (ids, ratios) = a.panes(w.id);
    let gap = (6.0 * z).round();
    let room = page.w() - gap * ids.len().saturating_sub(1) as f32;
    let mut x = page.l;
    for (n, t) in ids.iter().enumerate() {
        let wide = if n + 1 == ids.len() { page.r - x } else { (room * ratios[n]).round() };
        let r = Rect { l: x, t: page.t, r: x + wide, b: page.b };
        l.panes.push((*t, r));
        x += wide;
        if n + 1 < ids.len() { l.cells.push((Hit::Divider(n), Rect::at(x, page.t, gap, page.h()))); x += gap }
        if a.tabs.get(t).is_some_and(|t| t.view.is_none()) { home_cells(&mut l, a, *t, r, z) }
    }
    l
}

/// Moves the column and all that is on it.
fn slid(l: &mut Layout, x: f32, y: f32) {
    if x == 0.0 && y == 0.0 { return; }
    for (_, r) in &mut l.cells { *r = r.offset(x, y); }
    l.column = l.column.offset(x, y);
    l.list = l.list.offset(x, y);
}

fn tab_cells(l: &mut Layout, a: &App, w: &Win, t: u32, r: Rect, z: f32) {
    let seen = r.intersect(&l.list);
    if seen.is_empty() { return; }
    l.cells.push((Hit::Tab(t), r));
    let room = r.w() > 60.0 * z;
    let side = (20.0 * z).min(r.h());
    let mut x = r.r - 6.0 * z - side;
    let over = matches!(w.hover, Some(Hit::Tab(x) | Hit::CloseTab(x) | Hit::Sound(x)) if x == t);
    if room && (is(K::CLOSE_BTN, "always") || (over && is(K::CLOSE_BTN, "hover"))) { l.cells.push((Hit::CloseTab(t), Rect::at(x, r.t + (r.h() - side) / 2.0, side, side))); x -= side; }
    let tab = &a.tabs[&t];
    if room && (tab.sound || tab.muted) { l.cells.push((Hit::Sound(t), Rect::at(x, r.t + (r.h() - side) / 2.0, side, side))); }
}

fn field(r: Rect, z: f32) -> Rect {
    let w = (520.0 * z).min(r.w() - 32.0 * z);
    Rect::at(r.l + (r.w() - w) / 2.0, r.t + (r.h() * 0.3).round(), w, (40.0 * z).round())
}
fn home_cells(l: &mut Layout, a: &App, t: u32, r: Rect, z: f32) {
    let tab = &a.tabs[&t];
    if a.failure.is_some() { l.cells.push((Hit::Runtime, r)); return; }
    if !tab.url.is_empty() || tab.making { return; }
    let f = field(r, z);
    l.cells.push((Hit::Field(t), f));
    if tab.private || !b(K::HOME_SITES) { return; }
    let n = a.own_of(t).top.len().min(i(K::HOME_COUNT) as usize);
    let (tw, th) = (84.0 * z, 78.0 * z);
    let per = ((r.w() - 32.0 * z) / tw).floor().clamp(1.0, 8.0) as usize;
    for k in 0..n {
        let (row, col) = (k / per, k % per);
        let in_row = (n - row * per).min(per) as f32;
        let x = r.l + (r.w() - in_row * tw) / 2.0 + col as f32 * tw;
        let y = f.b + 28.0 * z + row as f32 * th;
        if y + th < r.b { l.cells.push((Hit::Site(k), Rect::at(x, y, tw, th))) }
    }
}

// ---- drawing

fn paint(h: isize) {
    let done = with(|a| {
        let Some(at) = a.wins.iter().position(|w| w.id == h) else { return };
        // Bringing the live tab into view needs the measurements first.
        let l = layout(a, &a.wins[at]);
        let act = a.active(h);
        if std::mem::take(&mut a.wins[at].reveal) {
            if let Some(r) = act.and_then(|t| full_rect(a, &a.wins[at], &l, t)) {
                let w = &mut a.wins[at];
                let (lo, hi, vl, vh) = if l.top { (r.l, r.r, l.list.l, l.list.r) } else { (r.t, r.b, l.list.t, l.list.b) };
                if lo < vl { w.scroll -= vl - lo } else if hi > vh { w.scroll += hi - vh }
            }
        }
        let most = (l.list_h - if l.top { l.list.w() } else { l.list.h() }).max(0.0);
        a.wins[at].scroll = a.wins[at].scroll.clamp(0.0, most);
        let mut l = layout(a, &a.wins[at]);
        let mut motion = std::mem::take(&mut a.wins[at].motion);
        let w = &a.wins[at];
        let sides = if (w.folded || w.full || b(K::AUTOHIDE)) && !w.peek { 0.0 } else { 1.0 };
        let spaces: Vec<u32> = a.spaces.iter().map(|s| s.id).collect();
        let live = a.cycling(h).or(act);
        let moving = motion.step(&mut l.cells, motion::Now { top: l.top, scroll: w.scroll, z: dpi(h) as f32 / 96.0, live, hover: w.hover, space: (w.space, spaces.iter().position(|s| *s == w.space).unwrap_or(0)), spaces: &spaces,
            load: act.and_then(|t| a.tabs.get(&t)).map_or(0.0, |t| t.loading as f32 / 100.0), pinned: &|t| a.tabs[&t].pinned });
        if *motion.side.get_or_insert(sides) != sides || moving { unsafe { SetTimer(Some(hw(h)), FRAME, 8, None); } }
        a.wins[at].motion = motion;
        let mut icons = HashMap::new();
        if is(K::GLYPH, "icon") {
            for (x, _) in &l.cells { if let Hit::Tab(t) = x { let u = a.tabs[t].url.clone(); if let Some(i) = a.icon(&u) { icons.insert(*t, i); } } }
        }
        let mut tops = HashMap::new();
        for (x, _) in &l.cells { if let Hit::Site(n) = x { let u = a.own_in(h).top[*n].0.clone(); if let Some(i) = a.icon(&u) { tops.insert(*n, i); } } }
        let mut marks = HashMap::new();
        for (x, _) in &l.cells { if let Hit::Mark(n) = x { let u = a.own_in(h).bookmarks.list[*n].url.clone(); if let Some(i) = a.icon(&u) { marks.insert(*n, i); } } }
        wall(a, &l);
        crate::card::see(a, a.wins[at].space);
        let a = &*a;
        draw::paint(hw(h), |c, _| draw_all(a, &a.wins[at], &l, c, &icons, &tops, &marks));
    });
    if done.is_none() { unsafe { let _ = ValidateRect(Some(hw(h)), None); } later(move || invalidate(h)); }
}
/// Where a tab is, seen or not.
fn full_rect(a: &App, w: &Win, l: &Layout, t: u32) -> Option<Rect> {
    let row: Vec<u32> = a.row(w).into_iter().filter(|x| !a.tabs[x].pinned).collect();
    let n = row.iter().position(|x| *x == t)? as f32;
    let count = row.len() as f32 + if !l.top && b(K::NEWTAB_BTN) { 1.0 } else { 0.0 };
    let each = l.list_h / count.max(1.0);
    Some(if l.top { Rect::at(l.list.l - w.scroll + n * each, l.list.t, each, l.list.h()) } else { Rect::at(l.list.l, l.list.t - w.scroll + n * each, l.list.w(), each) })
}
/// The picture behind a blank tab is held only while one is in sight.
fn wall(a: &mut App, l: &Layout) {
    let blank = l.panes.iter().any(|(t, _)| a.tabs.get(t).is_some_and(|t| t.url.is_empty()));
    if !blank || !is(K::HOME_BG, "image") { a.wall = None; return; }
    let path = s(K::HOME_IMAGE).to_string();
    if a.wall.as_ref().is_none_or(|w| w.0 != path) {
        let most = l.page.w().max(l.page.h()).max(800.0) as u32;
        let pic = draw::Bitmap::from_file(&path, most);
        a.wall = Some((path, pic));
    }
}

fn draw_all(a: &App, w: &Win, l: &Layout, c: &Canvas, icons: &HashMap<u32, std::rc::Rc<draw::Bitmap>>, tops: &HashMap<usize, std::rc::Rc<draw::Bitmap>>, marks: &HashMap<usize, std::rc::Rc<draw::Bitmap>>) {
    let z = dpi(w.id) as f32 / 96.0;
    let p = Palette::now();
    let act = a.active(w.id);
    let radius = i(K::RADIUS) as f32 * z;
    let size = i(K::FONT_SZ) as f32 * z;
    let ink = Style::new(size, p.ink);
    c.fill(client(w.id), p.frame);
    let m = &w.motion;
    for (t, r) in &l.panes {
        draw_pane(a, *t, *r, c, &p, z, l.round);
        // The page's window has corners cut in whole pixels; this line runs smoothly round them.
        let front = l.panes.len() > 1 && Some(*t) == act;
        if front { c.stroke_round(r.inset(-0.75 * z), l.round + 0.75 * z, p.accent, 1.0, 1.5 * z) }
        else if l.round > 0.0 || l.panes.len() > 1 { c.stroke_round(r.inset(-0.5), l.round + 0.5, edge(&p), 1.0, 1.0) }
    }
    let pill = |c: &Canvas| if let Some(r) = m.pill {
        c.round(r, radius, p.wash, 1.0);
        if !draw::is_dark() { c.stroke_round(r.inset(0.5), radius - 0.5, edge(&p), 0.8, 1.0) }
    };
    let glyph = |c: &Canvas, x: Icon, r: Rect, col: u32| c.icon(x, r.center((16.0 * z).round(), (16.0 * z).round()), col, 1.25 * z);
    let draw_tab = |c: &Canvas, t: u32, r: Rect| {
        let tab = &a.tabs[&t];
        let live = match a.cycling(w.id) { Some(x) => x == t, None => act == Some(t) };
        let also = !live && l.panes.len() > 1 && l.panes.iter().any(|(x, _)| *x == t);
        let glow = m.glow(Hit::Tab(t));
        let fade = m.alpha(Hit::Tab(t));
        if !live {
            if tab.pinned { c.round(r, radius, p.ink, 0.045) }
            if also || glow > 0.0 { c.round(r, radius, p.ink, 0.06 * if also { 1.0 } else { glow }) }
        }
        let asleep = tab.view.is_none() && !tab.url.is_empty() && !tab.making && b(K::DIM);
        let alpha = if asleep && !live { 0.7 } else { 1.0 } * fade;
        let col = if live { p.ink } else if asleep { draw::mix(p.muted, p.frame, 0.2) } else { p.muted };
        let col = draw::mix(p.frame, col, fade);
        let small = tab.pinned || l.narrow || r.w() < 60.0 * z;
        let side = 16.0 * z;
        let gr = if small { r.center(side, side) } else { Rect::at(r.l + 9.0 * z, r.t + (r.h() - side) / 2.0, side, side) };
        let mut x = r.l + 10.0 * z;
        if small || !is(K::GLYPH, "none") {
            if tab.private { c.icon(Icon::Private, gr, p.accent, 1.3 * z) }
            else if tab.url.starts_with(web::ORIGIN) { c.icon(own_icon(&tab.url), gr, col, 1.3 * z) }
            else if let Some(i) = icons.get(&t) { c.image(i, gr, alpha) }
            else if tab.url.is_empty() { c.icon(Icon::Search, gr, col, 1.3 * z) }
            else { letter(c, &a.label(tab), &tab.url, gr, col, &p, z) }
            x = gr.r + 9.0 * z;
        }
        if !small {
            let end = l.cells.iter().filter_map(|(h, r)| matches!(h, Hit::CloseTab(x) | Hit::Sound(x) if *x == t).then_some(r.l)).fold(r.r - 8.0 * z, f32::min);
            c.text(&a.label(tab), Rect { l: x, r: end - 2.0 * z, ..r }, &Style { color: col, ..ink });
        } else if tab.sound || tab.muted { c.icon(if tab.muted { Icon::Muted } else { Icon::Sound }, Rect::at(r.r - 13.0 * z, r.t + 2.0 * z, 11.0 * z, 11.0 * z), p.muted, 1.2 * z) }
        if tab.loading > 0 && b(K::LOADLINE) && (!live || l.bar.is_empty()) { c.round(Rect::at(r.l + 8.0 * z, r.b - 2.5 * z, (r.w() - 16.0 * z) * tab.loading as f32 / 100.0, 2.0 * z), z, p.accent, 1.0) }
    };
    let folders = if l.marks.is_empty() { vec![] } else { bookmarks::bar(&a.own_in(w.id).bookmarks.list).1 };
    // A cell of the bookmark bar: its picture, then its name.
    let mark = |c: &Canvas, hit: Hit, r: Rect, name: &str, picture: &dyn Fn(Rect)| {
        c.round(r, radius, p.ink, 0.07 * m.glow(hit));
        let g = Rect::at(r.l + 7.0 * z, r.t + (r.h() - 16.0 * z) / 2.0, 16.0 * z, 16.0 * z);
        picture(g);
        c.text(name, Rect { l: g.r + 6.0 * z, r: r.r - 7.0 * z, ..r }, &Style { color: if w.hover == Some(hit) { p.ink } else { p.muted }, ..ink });
    };
    let each = |c: &Canvas, scrolled: bool| for (hit, r) in &l.cells {
        let hot = w.hover == Some(*hit);
        let in_list = match hit { Hit::Tab(t) | Hit::CloseTab(t) | Hit::Sound(t) => !a.tabs[t].pinned, Hit::NewTab => !l.top, _ => false };
        if in_list != scrolled { continue; }
        match *hit {
            Hit::Tab(t) => draw_tab(c, t, *r),
            Hit::CloseTab(_) => { c.round(*r, 5.0 * z, p.ink, 0.10 * m.glow(*hit)); c.icon(Icon::Close, r.center(12.0 * z, 12.0 * z), if hot { p.ink } else { p.muted }, 1.25 * z) }
            Hit::Sound(t) => glyph(c, if a.tabs[&t].muted { Icon::Muted } else { Icon::Sound }, *r, if hot { p.ink } else { p.muted }),
            Hit::NewTab => {
                c.round(*r, radius, p.ink, 0.06 * m.glow(*hit));
                let col = if hot { p.muted } else { draw::mix(p.muted, p.frame, 0.35) };
                if l.top || l.narrow { glyph(c, Icon::Plus, *r, col) } else {
                    c.icon(Icon::Plus, Rect::at(r.l + 9.0 * z, r.t + (r.h() - 16.0 * z) / 2.0, 16.0 * z, 16.0 * z), col, 1.3 * z);
                    c.text("New tab", Rect { l: r.l + 34.0 * z, ..*r }, &Style { color: col, ..ink });
                }
            }
            Hit::Run(cmd) => {
                let tab = act.and_then(|t| a.tabs.get(&t));
                let site = tab.and_then(|t| address::site(&t.url));
                let (icon, on) = match cmd {
                    Cmd::Back => (Icon::Back, act.is_some_and(|t| a.can_back(t))),
                    Cmd::Forward => (Icon::Forward, act.and_then(|t| a.view(t)).is_some_and(|v| v.can(false))),
                    Cmd::Reload => (if tab.is_some_and(|t| t.loading > 0) { Icon::Stop } else { Icon::Reload }, tab.is_some_and(|t| !t.url.is_empty())),
                    Cmd::Bookmark => (if tab.is_some_and(|t| a.own_in(w.id).bookmarks.has(&t.url)) { Icon::BookmarkFilled } else { Icon::Bookmark }, tab.is_some_and(|t| !t.url.is_empty())),
                    Cmd::ShieldSite => (Icon::Shield, b(K::SHIELD) && site.is_some_and(|s| !address::host_in(&s, &settings::l(K::SHIELD_OFF)))),
                    Cmd::ToggleColumn => (Icon::Sidebar, true), Cmd::Bookmarks => (Icon::Bookmark, true), Cmd::History => (Icon::History, true), Cmd::Downloads => (Icon::Download, true), _ => (Icon::Settings, true),
                };
                // The two in the address show themselves when the pointer is there, or when they have something to say.
                let inner = matches!(cmd, Cmd::Bookmark | Cmd::ShieldSite);
                let seen = if !inner { 1.0 } else if cmd == Cmd::Bookmark && icon == Icon::BookmarkFilled || cmd == Cmd::ShieldSite && !on && tab.is_some_and(|t| t.url.starts_with("http")) && b(K::SHIELD) { 1.0 }
                    else { [Hit::Address, Hit::Run(Cmd::Bookmark), Hit::Run(Cmd::ShieldSite)].into_iter().map(|h| m.glow(h)).fold(0.0, f32::max) };
                if seen <= 0.0 { continue; }
                if on || inner { c.round(if inner { *r } else { r.inset(z) }, if inner { (radius - 2.0 * z).max(0.0) } else { radius }, p.ink, 0.07 * m.glow(*hit)) }
                let busy = cmd == Cmd::Downloads && a.downloads.running() > 0;
                let col = if busy { p.accent } else if on { if hot { p.ink } else { p.muted } } else { draw::mix(p.muted, p.frame, 0.65) };
                glyph(c, icon, *r, draw::mix(p.frame, col, seen));
            }
            Hit::Address => {
                let near = [Hit::Address, Hit::Run(Cmd::Bookmark), Hit::Run(Cmd::ShieldSite)].into_iter().map(|h| m.glow(h)).fold(0.0, f32::max);
                c.round(*r, radius, p.ink, 0.045 + 0.03 * near);
                let Some(tab) = act.and_then(|t| a.tabs.get(&t)) else { continue };
                let (text, icon) = address_text(a, tab);
                let plain = tab.url.starts_with("http://") && !address::host(&tab.url).is_some_and(address::is_local);
                // A lock on every page says nothing; only its absence does.
                let quiet = tab.url.starts_with("https:") && !tab.private || tab.url.starts_with("http:") && !plain && !tab.private;
                let col = if plain { 0xb45309 } else { p.muted };
                let style = Style { color: if tab.url.is_empty() { p.muted } else { p.ink }, ..ink };
                let room = Rect { l: r.l + 60.0 * z, r: r.r - 60.0 * z, ..*r };
                let side = 14.0 * z;
                if !b(K::ADDRESS_MID) || is(K::ADDRESS_SHOWS, "full") || room.w() < 80.0 * z {
                    if !quiet { c.icon(icon, Rect::at(r.l + 9.0 * z, r.t + (r.h() - side) / 2.0, side, side), col, 1.2 * z) }
                    let end = l.cells.iter().filter(|(h, _)| matches!(h, Hit::Run(Cmd::Bookmark | Cmd::ShieldSite))).map(|(_, x)| x.l - 4.0 * z).fold(r.r - 10.0 * z, f32::min);
                    c.text(&text, Rect { l: r.l + if quiet { 11.0 } else { 29.0 } * z, r: end, ..*r }, &style);
                } else {
                    let wide = draw::measure(&text, &style).min(room.w() - if quiet { 0.0 } else { side + 6.0 * z });
                    let all = wide + if quiet { 0.0 } else { side + 6.0 * z };
                    let mut x = room.l + ((room.w() - all) / 2.0).round();
                    if !quiet { c.icon(icon, Rect::at(x, r.t + (r.h() - side) / 2.0, side, side), col, 1.2 * z); x += side + 6.0 * z; }
                    c.text(&text, Rect { l: x, r: x + wide + 1.0, ..*r }, &style);
                }
                if tab.loading > 0 && b(K::LOADLINE) { c.round(Rect::at(r.l + radius, r.b - 2.0 * z, (r.w() - 2.0 * radius) * m.load(), 1.5 * z), 0.75 * z, p.accent, 1.0) }
            }
            Hit::Min | Hit::Max | Hit::Close => {
                let red = *hit == Hit::Close && hot;
                let glow = m.glow(*hit);
                if *hit == Hit::Close { c.fill_a(*r, 0xc42b1c, glow) } else { c.fill_a(*r, p.ink, 0.07 * glow) }
                let icon = match hit { Hit::Min => Icon::Min, Hit::Close => Icon::Close, _ => if unsafe { IsZoomed(hw(w.id)).as_bool() } { Icon::Restore } else { Icon::Max } };
                c.icon(icon, r.center(16.0 * z, 16.0 * z), if red { 0xffffff } else { p.ink }, z.max(1.0));
            }
            Hit::Marks => {
                c.round(*r, radius, p.ink, 0.07 * m.glow(*hit));
                glyph(c, Icon::Grid, *r, if hot { p.ink } else { p.muted });
                c.fill(Rect::at((r.r + 4.0 * z).round(), r.t + 4.0 * z, z.round().max(1.0), r.h() - 8.0 * z), p.hairline);
            }
            Hit::Mark(n) => if let Some(b) = a.own_in(w.id).bookmarks.list.get(n) {
                mark(c, *hit, *r, &b.title, &|g| match marks.get(&n) { Some(i) => c.image(i, g, 1.0), None => letter(c, &b.title, &b.url, g, p.muted, &p, z) });
            }
            Hit::MarkFolder(n) => if let Some(f) = folders.get(n) { mark(c, *hit, *r, f, &|g| c.icon(Icon::Folder, g, p.muted, 1.3 * z)) }
            Hit::Ext(n) => if let Some(e) = a.exts_of(w.id).and_then(|e| e.get(n)) {
                let open = a.popup.as_ref().is_some_and(|p| p.owner == w.id && p.ext == e.id);
                c.round(r.inset(z), radius, p.ink, 0.07 * if open { 1.0 } else { m.glow(*hit) });
                let g = r.center((16.0 * z).round(), (16.0 * z).round());
                match &e.icon { Some(i) => c.image(i, g, 1.0), None => letter(c, &e.name, "", g, p.muted, &p, z) }
            }
            Hit::Puzzle => { c.round(r.inset(z), radius, p.ink, 0.07 * m.glow(*hit)); glyph(c, Icon::Puzzle, *r, if hot { p.ink } else { p.muted }) }
            Hit::MarkMore => {
                c.round(*r, radius, p.ink, 0.07 * m.glow(*hit));
                c.text("»", *r, &Style { color: if hot { p.ink } else { p.muted }, ..ink }.align(Align::Center));
            }
            Hit::Profile => { c.round(r.inset(z), radius, p.ink, 0.07 * m.glow(*hit)); crate::card::face(c, a, w.space, r.center((20.0 * z).round(), (20.0 * z).round())) }
            Hit::Space(id) => {
                let on = w.space == id;
                let d = if on { 8.0 } else { 6.0 } * z;
                c.round(r.center(d, d), d / 2.0, a.space_colour(id), if hot || on { 1.0 } else { 0.55 });
            }
            _ => {}
        }
    };
    let listed = act.and_then(|t| a.tabs.get(&t)).is_some_and(|t| !t.pinned);
    if !listed { pill(c) }
    each(c, false);
    c.clip(l.list, || { if listed { pill(c) } each(c, true) });
    for (hit, r) in &l.cells {
        match *hit {
            Hit::Field(_) => {
                let rad = (radius + 4.0 * z).min(r.h() / 2.0);
                c.round(*r, rad, p.ground, 1.0);
                c.stroke_round(r.inset(0.5), rad - 0.5, draw::mix(p.hairline, p.muted, 0.6 * m.glow(*hit)), 1.0, 1.0);
                c.icon(Icon::Search, Rect::at(r.l + 14.0 * z, r.t + (r.h() - 16.0 * z) / 2.0, 16.0 * z, 16.0 * z), p.muted, 1.4 * z);
                c.text("Search or type an address", Rect { l: r.l + 40.0 * z, ..*r }, &Style::new(size + z, p.muted));
            }
            Hit::Site(n) => {
                c.round(r.inset(3.0 * z), radius + 2.0 * z, p.ink, 0.06 * m.glow(*hit));
                let g = Rect::at(r.l + (r.w() - 28.0 * z) / 2.0, r.t + 12.0 * z, 28.0 * z, 28.0 * z);
                let (url, title) = &a.own_in(w.id).top[n];
                match tops.get(&n) { Some(i) => c.image(i, g.center(24.0 * z, 24.0 * z), 1.0), None => letter(c, "", url, g, p.muted, &p, z) }
                let name = address::site(url).unwrap_or_else(|| title.clone());
                c.text(&name, Rect { l: r.l + 6.0 * z, r: r.r - 6.0 * z, t: g.b + 4.0 * z, b: r.b - 6.0 * z }, &Style::new(11.5 * z, p.muted).align(Align::Center));
            }
            _ => {}
        }
    }
}
/// The line round a card, on the frame.
fn edge(p: &Palette) -> u32 { draw::mix(p.frame, p.ink, if draw::is_dark() { 0.10 } else { 0.09 }) }
fn letter(c: &Canvas, label: &str, url: &str, r: Rect, col: u32, p: &Palette, z: f32) {
    let site = address::site(url).unwrap_or_default();
    let ch = site.chars().chain(label.chars()).find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    c.round(r, 4.0 * z, p.ink, 0.08);
    c.letter(&ch, r, &Style { size: r.h() * 0.62, color: col, weight: 600, align: Align::Center, ellipsis: false });
}
fn own_icon(url: &str) -> Icon {
    match url.trim_start_matches(web::ORIGIN).split('#').next().unwrap_or("") { "history" => Icon::History, "bookmarks" => Icon::Bookmark, "downloads" => Icon::Download, "extensions" => Icon::Puzzle, _ => Icon::Settings }
}
fn address_text(a: &App, t: &Tab) -> (String, Icon) {
    if t.url.is_empty() { return ("Search or type an address".into(), if t.private { Icon::Private } else { Icon::Search }); }
    if let Some(n) = t.url.strip_prefix(web::ORIGIN) { return (format!("search://{n}"), own_icon(&t.url)); }
    let icon = if t.private { Icon::Private } else if t.url.starts_with("https:") { Icon::Lock } else { Icon::Unlocked };
    let text = match &*s(K::ADDRESS_SHOWS) { "full" => t.url.clone(), "title" => a.label(t), _ => address::site(&t.url).unwrap_or_else(|| address::pretty(&t.url)) };
    (text, icon)
}
fn draw_pane(a: &App, t: u32, r: Rect, c: &Canvas, p: &Palette, z: f32, round: f32) {
    let Some(tab) = a.tabs.get(&t) else { return };
    if tab.view.is_some() { return; }
    c.round(r, round, if tab.private { Palette::private().ground } else { p.ground }, 1.0);
    if let Some(why) = &a.failure {
        let m = Rect::at(r.l + 24.0 * z, r.t + r.h() * 0.35, r.w() - 48.0 * z, 30.0 * z);
        c.text("Chromium didn't start", m, &Style::new(18.0 * z, p.ink).weight(600).align(Align::Center));
        c.text("Rusearch runs pages with Microsoft's WebView2, which this PC may not have. Click to get it, then open Rusearch again.", m.offset(0.0, 34.0 * z), &Style::new(13.0 * z, p.muted).align(Align::Center));
        c.text(why, m.offset(0.0, 60.0 * z), &Style::new(12.0 * z, p.muted).align(Align::Center));
        return;
    }
    if !tab.url.is_empty() { return; }
    if !tab.private {
        let (c1, c2) = (settings::color(K::HOME_C1).unwrap_or(p.ground), settings::color(K::HOME_C2).unwrap_or(p.ground));
        match &*s(K::HOME_BG) {
            "color" => c.round(r, round, c1, 1.0),
            "gradient" => c.gradient(r, c1, c2, i(K::HOME_ANGLE) as f32),
            "image" => if let Some((_, Some(pic))) = &a.wall { c.clip(r, || c.image_cover(pic, r)) },
            _ => {}
        }
        if round > 0.0 && matches!(&*s(K::HOME_BG), "gradient" | "image") { c.corners(r, round, p.frame) }
    }
    let line = if tab.private { "Private: nothing here is kept once it closes".to_string() } else { s(K::HOME_TEXT).to_string() };
    if !line.is_empty() {
        let f = field(r, z);
        c.text(&line, Rect { t: f.t - 52.0 * z, b: f.t - 14.0 * z, ..r }, &Style::new(if tab.private { 14.0 } else { 22.0 } * z, p.ink).weight(500).align(Align::Center));
    }
}

// ---- making windows

pub fn create(a: &mut App, at: Option<[i32; 4]>, popup: bool, _fresh: bool) -> isize {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let inst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    ONCE.call_once(|| unsafe {
        let icon = LoadIconW(Some(inst.into()), PCWSTR(1 as *const u16)).unwrap_or_default();
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32, style: CS_DBLCLKS, lpfnWndProc: Some(proc), hInstance: inst.into(), hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), lpszClassName: CLASS, ..Default::default()
        });
    });
    let front = a.front().and_then(|h| { let mut r = RECT::default(); unsafe { GetWindowRect(hw(h), &mut r).ok()?; } Some(r) });
    let at = match at {
        Some([x, _, w, h]) if x == i32::MIN => { let f = front.unwrap_or_default(); Some([(f.left + f.right - w) / 2, (f.top + f.bottom - h) / 2, w + 16, h + 48]) }
        None => front.map(|f| [f.left + 32, f.top + 32, f.right - f.left, f.bottom - f.top]),
        x => x,
    }.filter(|[x, y, w, h]| {
        let r = RECT { left: *x, top: *y, right: x + w, bottom: y + 40 };
        *w > 200 && *h > 150 && !unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) }.is_invalid()
    });
    let [x, y, w, h] = at.unwrap_or([CW_USEDEFAULT, CW_USEDEFAULT, 1280, 840]);
    let hwnd = unsafe { CreateWindowExW(WS_EX_APPWINDOW, CLASS, w!("Rusearch"), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, x, y, w, h, None, None, Some(inst.into()), None) }.unwrap_or_default();
    // Inside the screen, whatever its size and scale; a first window in the middle of it.
    unsafe {
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() && GetWindowRect(hwnd, &mut r).is_ok() {
            let k = m.rcWork;
            let (kw, kh) = (k.right - k.left, k.bottom - k.top);
            let z = GetDpiForWindow(hwnd).max(96) as i32;
            let (w, h) = if at.is_some() { ((r.right - r.left).min(kw), (r.bottom - r.top).min(kh)) } else { ((1280 * z / 96).min(kw * 94 / 100), (840 * z / 96).min(kh * 94 / 100)) };
            let (x, y) = if at.is_some() { (r.left.min(k.right - w).max(k.left), r.top.min(k.bottom - h).max(k.top)) } else { (k.left + (kw - w) / 2, k.top + (kh - h) / 2) };
            let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    let id = hwnd.0 as isize;
    let space = a.wins.iter().max_by_key(|w| w.used).map(|w| w.space).unwrap_or(a.spaces[0].id);
    a.wins.push(Win { id, order: vec![], active: HashMap::new(), splits: vec![], space, used: tick(), popup, folded: false, peek: false, reveal: true, scroll: 0.0, full: false, page_full: None,
        hover: None, press: None, drag: None, before_full: None, tracking: false, motion: Motion::default() });
    dress(id);
    unsafe {
        // Makes Windows ask again for the client area, now that it is ours to answer.
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        later(move || { let _ = ShowWindow(hw(id), if IsZoomed(hw(id)).as_bool() { SW_SHOWMAXIMIZED } else { SW_SHOW }); });
    }
    id
}
/// The frame's own look: dark or light, corners, on top.
pub fn dress(h: isize) {
    let dark = windows::core::BOOL(draw::is_dark() as i32);
    let round = match &*s(K::CORNERS) { "square" => DWMWCP_DONOTROUND, "small" => DWMWCP_ROUNDSMALL, _ => DWMWCP_ROUND };
    unsafe {
        let _ = DwmSetWindowAttribute(hw(h), DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(hw(h), DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4);
        let _ = SetWindowPos(hw(h), Some(if b(K::ON_TOP) { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}
pub fn invalidate(h: isize) { unsafe { let _ = InvalidateRect(Some(hw(h)), None, false); } }
pub fn close(h: isize) { post(move |a| a.close_window(h)) }
pub fn destroy(h: isize) { later(move || unsafe { let _ = DestroyWindow(hw(h)); }) }
pub fn hide(h: isize) { later(move || unsafe { let _ = ShowWindow(hw(h), SW_HIDE); }) }
pub fn maximize(h: isize) { unsafe { let _ = ShowWindow(hw(h), SW_SHOWMAXIMIZED); } }
pub fn focus(h: isize) { later(move || unsafe { if GetForegroundWindow() == hw(h) { let _ = SetFocus(Some(hw(h))); } }) }
pub fn title(h: isize, t: &str) { let t = HSTRING::from(if t.is_empty() { "Rusearch".into() } else { format!("{t} – Rusearch") }); later(move || unsafe { let _ = SetWindowTextW(hw(h), &t); }) }
pub fn raise(h: isize) { later(move || unsafe { if IsIconic(hw(h)).as_bool() { let _ = ShowWindow(hw(h), SW_RESTORE); } let _ = SetForegroundWindow(hw(h)); }) }
pub fn placement(h: isize) -> ([i32; 4], bool) {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe { let _ = GetWindowPlacement(hw(h), &mut p); }
    let r = p.rcNormalPosition;
    ([r.left, r.top, r.right - r.left, r.bottom - r.top], p.showCmd == SW_SHOWMAXIMIZED.0 as u32 || p.flags.contains(WPF_RESTORETOMAXIMIZED))
}
pub fn fullscreen(a: &mut App, h: isize) {
    let Some(w) = a.win_mut(h) else { return };
    let want = w.full || w.page_full.is_some();
    unsafe {
        if want && w.before_full.is_none() {
            let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let _ = GetWindowPlacement(hw(h), &mut p);
            let style = GetWindowLongPtrW(hw(h), GWL_STYLE);
            w.before_full = Some((style, p));
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(hw(h), MONITOR_DEFAULTTONEAREST), &mut m);
            let r = m.rcMonitor;
            later(move || {
                SetWindowLongPtrW(hw(h), GWL_STYLE, style & !(WS_OVERLAPPEDWINDOW.0 as isize));
                let _ = SetWindowPos(hw(h), Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_NOOWNERZORDER);
            });
        } else if !want {
            if let Some((style, p)) = w.before_full.take() {
                later(move || {
                    SetWindowLongPtrW(hw(h), GWL_STYLE, style);
                    let _ = SetWindowPlacement(hw(h), &p);
                    let _ = SetWindowPos(hw(h), None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
                });
            }
        }
    }
    a.place(h);
    a.repaint(h);
}
/// Where a cell is, on the screen.
pub fn cell(a: &App, h: isize, hit: Hit) -> Option<RECT> {
    let r = layout(a, a.win(h)?).cells.iter().find(|(x, _)| *x == hit)?.1;
    let mut p = POINT::default();
    unsafe { let _ = ClientToScreen(hw(h), &mut p); }
    Some(r.offset(p.x as f32, p.y as f32).to_rect())
}
/// Where the floating field goes, on the screen.
pub fn panel_rect(a: &App, h: isize, mode: Mode) -> RECT {
    let z = dpi(h) as f32 / 96.0;
    let Some(w) = a.win(h) else { return RECT::default() };
    let l = layout(a, w);
    let find = |f: fn(&Hit) -> bool| l.cells.iter().find(|(x, _)| f(x)).map(|(_, r)| *r);
    let act = a.active(h);
    let r = match mode {
        Mode::Find => { let r = l.panes.iter().find(|(t, _)| Some(*t) == act).map(|(_, r)| *r).unwrap_or(l.page); let wide = (360.0 * z).min(r.w() - 16.0 * z); Rect::at(r.r - wide - 20.0 * z, r.t + 8.0 * z, wide, 42.0 * z) }
        Mode::Address => {
            let home = l.cells.iter().find(|(x, _)| matches!(x, Hit::Field(t) if Some(*t) == act)).map(|(_, r)| *r);
            home.or_else(|| find(|x| *x == Hit::Address)).map(|r| if r.w() < 420.0 * z { let wide = (420.0 * z).min(client(h).w() - 16.0 * z); Rect::at(r.l.min(client(h).r - wide - 8.0 * z), r.t, wide, r.h()) } else { r }).unwrap_or_else(|| field(l.page, z))
        }
        _ => { let f = field(l.page, z); Rect { t: l.page.t + l.page.h() * 0.16, b: l.page.t + l.page.h() * 0.16 + f.h(), ..f } }
    };
    let mut p = POINT { x: r.l as i32, y: r.t as i32 };
    unsafe { let _ = ClientToScreen(hw(h), &mut p); }
    RECT { left: p.x, top: p.y, right: p.x + r.w() as i32, bottom: p.y + r.h().max(38.0 * z) as i32 }
}

impl App {
    /// Puts every page of the window where it belongs, and hides the rest.
    pub fn place(&mut self, h: isize) {
        let Some(w) = self.win(h) else { return };
        let away = unsafe { IsIconic(hw(h)).as_bool() };
        let l = layout(self, w);
        let previews: Vec<u32> = self.previews.iter().map(|p| p.tab).collect();
        for t in self.tabs.values_mut().filter(|t| t.win == h && !previews.contains(&t.id)) {
            let at = l.panes.iter().find(|(x, _)| *x == t.id).map(|(_, r)| *r);
            let Some(v) = &mut t.view else { continue };
            match at {
                Some(r) if !away && !t.url.is_empty() => { v.place(r.to_rect(), l.round as i32); v.show(true) }
                _ => if v.shown { v.show(false); t.seen = app::now() },
            }
        }
        self.place_previews(h);
        if self.panel.as_ref().is_some_and(|p| p.win == h) {
            let mode = self.panel.as_ref().map(|p| p.mode).unwrap_or(Mode::Address);
            crate::panel::place(panel_rect(self, h, mode), dpi(h));
        }
    }

    /// Where a page goes in its window, if it is in sight.
    pub fn pane_rect(&self, h: isize, t: u32) -> Option<(Rect, f32)> {
        let l = layout(self, self.win(h)?);
        l.panes.iter().find(|(x, _)| *x == t).map(|(_, r)| (*r, l.round))
    }
    /// One frame of whatever is moving.
    fn frame(&mut self, h: isize) {
        let auto = b(K::AUTOHIDE);
        let Some(w) = self.win_mut(h) else { return };
        let to = if (w.folded || w.full || auto) && !w.peek && !w.popup { 0.0 } else { 1.0 };
        if w.motion.step_side(to) { self.place(h); return self.repaint(h); }
        let Some(w) = self.win(h) else { return };
        let l = layout(self, w);
        let blank = l.panes.iter().any(|(t, _)| self.tabs.get(t).is_some_and(|t| t.view.is_none()));
        if blank { return self.repaint(h); }
        for r in [l.column, l.bar, l.marks] { if !r.is_empty() { unsafe { let _ = InvalidateRect(Some(hw(h)), Some(&r.to_rect()), false); } } }
    }

    fn hit(&self, h: isize, x: i32, y: i32) -> Option<Hit> {
        let w = self.win(h)?;
        let l = layout(self, w);
        let (x, y) = (x as f32, y as f32);
        l.cells.iter().rev().find(|(hit, r)| r.contains(x, y) && match hit {
            Hit::Tab(t) | Hit::CloseTab(t) | Hit::Sound(t) if !self.tabs[t].pinned => l.list.contains(x, y),
            _ => true,
        }).map(|(h, _)| *h)
    }

    fn hovered(&mut self, h: isize, x: i32, y: i32) {
        let hit = self.hit(h, x, y);
        let Some(w) = self.win_mut(h) else { return };
        if hit == Some(Hit::Strip) && !w.peek && w.press.is_none() {
            w.peek = true;
            unsafe { SetTimer(Some(app::hub()), app::T_EDGE, 150, None); }
            self.place(h);
            return self.repaint(h);
        }
        if w.hover != hit {
            w.hover = hit;
            if let Some(Hit::Tab(_)) = hit { unsafe { SetTimer(Some(app::hub()), app::T_HOVER, 120, None); } }
            self.repaint(h)
        }
    }
    /// Puts a hidden column away once the pointer has left it.
    pub fn edge(&mut self) {
        let mut p = POINT::default();
        unsafe { let _ = GetCursorPos(&mut p); }
        let mut out = false;
        for h in self.wins.iter().filter(|w| w.peek).map(|w| w.id).collect::<Vec<_>>() {
            let Some(w) = self.win(h) else { continue };
            let mut q = p;
            unsafe { let _ = ScreenToClient(hw(h), &mut q); }
            let over = layout(self, w).column.inset(-12.0).contains(q.x as f32, q.y as f32);
            if over || w.press.is_some() || self.panel.is_some() { out = true; continue; }
            if let Some(w) = self.win_mut(h) { w.peek = false; w.hover = None; }
            self.place(h);
            self.repaint(h);
        }
        if !out { unsafe { let _ = KillTimer(Some(app::hub()), app::T_EDGE); } }
    }

    fn pressed(&mut self, h: isize, x: i32, y: i32) {
        let Some(hit) = self.hit(h, x, y) else { return };
        let was = self.active(h);
        if let Some(w) = self.win_mut(h) { w.press = Some((hit, x, y)); w.drag = None; }
        if let Hit::Tab(t) = hit { if was != Some(t) { self.activate(t); if let Some(w) = self.win_mut(h) { w.press = Some((Hit::Frame, x, y)); w.drag = None; w.hover = Some(Hit::Tab(t)); w.press = Some((Hit::Tab(t), x, i32::MIN + y)); } } }
        self.repaint(h);
    }
    fn dragged(&mut self, h: isize, x: i32, y: i32) {
        let Some(w) = self.win(h) else { return };
        let Some((hit, x0, y0)) = w.press else { return };
        let fresh = y0 < i32::MIN / 2;
        let y0 = if fresh { y0 - i32::MIN } else { y0 };
        let l = layout(self, w);
        let z = dpi(h) as f32 / 96.0;
        match hit {
            Hit::SideEdge => {
                let wide = if is(K::TABS_AT, "right") { client(h).r - x as f32 } else { x as f32 };
                if let Some(w) = self.win_mut(h) { w.motion.snap = true }
                let _ = settings::set(K::SIDE_W, &serde_json::json!((wide / z).round() as i64));
                self.place(h);
                self.repaint(h);
            }
            Hit::Divider(n) => {
                let act = self.active(h);
                let page = l.page;
                let start = l.panes[n].1.l;
                if let Some(w) = self.win_mut(h) {
                    if let Some((_, r)) = w.splits.iter_mut().find(|(s, _)| act.is_some_and(|t| s.contains(&t))) {
                        let both = r[n] + r[n + 1];
                        let want = ((x as f32 - start) / page.w()).clamp(both * 0.15, both * 0.85);
                        r[n] = want;
                        r[n + 1] = both - want;
                    }
                }
                self.place(h);
                self.repaint(h);
            }
            Hit::Tab(t) => {
                if w.drag.is_none() && (x - x0).abs().max((y - y0).abs()) as f32 <= 6.0 * z { return; }
                let started = w.drag.is_none();
                if let Some(w) = self.win_mut(h) { w.drag = Some(t) }
                if started { unsafe { if let Ok(c) = LoadCursorW(None, IDC_HAND) { SetCursor(Some(c)); } } }
                let Some(Hit::Tab(o)) = self.hit(h, x, y) else { return };
                if o == t || !self.tabs.contains_key(&t) || self.tabs[&o].pinned != self.tabs[&t].pinned { return; }
                let row = self.win(h).map(|w| self.row(w)).unwrap_or_default();
                let (Some(from), Some(to)) = (row.iter().position(|x| *x == t), row.iter().position(|x| *x == o)) else { return };
                let before = if from < to { row.get(to + 1).copied().filter(|n| self.tabs[n].pinned == self.tabs[&t].pinned) } else { Some(o) };
                self.move_tab(t, h, before);
            }
            _ => {}
        }
    }
    fn released(&mut self, h: isize, x: i32, y: i32) {
        let Some((hit, _, y0)) = self.win_mut(h).and_then(|w| w.press.take()) else { return };
        let drag = self.win_mut(h).and_then(|w| w.drag.take());
        let now = self.hit(h, x, y);
        if let Some(t) = drag { self.dropped(h, t, x, y); return self.repaint(h); }
        self.repaint(h);
        match hit {
            Hit::SideEdge => return self.save_settings(),
            Hit::Divider(_) => return self.dirty(),
            // The tab you were already on: its address, when nothing else shows it.
            Hit::Tab(t) if now == Some(hit) && y0 > i32::MIN / 2 && !b(K::TOOLBAR) => { let blank = self.tabs.get(&t).is_some_and(|t| t.url.is_empty()); return self.open_address(blank) }
            _ => if now != Some(hit) { return },
        }
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        match hit {
            Hit::CloseTab(t) => self.close_tab(t),
            Hit::Sound(t) => self.mute(t),
            Hit::NewTab => self.new_tab(h, false),
            Hit::Run(Cmd::Reload) if self.active(h).is_some_and(|t| self.tabs[&t].loading > 0) => self.run(Cmd::Stop),
            Hit::Run(c) => self.run(c),
            Hit::Address => { let blank = self.active(h).is_some_and(|t| self.tabs[&t].url.is_empty()); self.open_address(blank) }
            Hit::Field(t) => { if self.active(h) != Some(t) { self.activate(t) } else { self.open_address(true) } }
            Hit::Site(n) => if let (Some(t), Some((u, _))) = (self.active(h), self.own_in(h).top.get(n).cloned()) { if ctrl { self.open_from(t, &u, false); } else { self.close_panel(); self.go(t, &u) } },
            Hit::Space(id) => self.go_space(id),
            Hit::Profile => crate::card::toggle(self, h),
            Hit::Marks => self.run(Cmd::Bookmarks),
            Hit::Mark(n) => if let Some(u) = self.own_in(h).bookmarks.list.get(n).map(|b| b.url.clone()) { open_mark(self, h, &u, ctrl) },
            Hit::MarkFolder(_) | Hit::MarkMore => later(move || marks_menu(h, hit)),
            Hit::Ext(n) => if let Some(id) = self.exts_of(h).and_then(|e| e.get(n)).map(|e| e.id.clone()) { self.ext_run(h, &id) },
            Hit::Puzzle => later(move || puzzle_menu(h)),
            Hit::Min => later(move || unsafe { let _ = ShowWindow(hw(h), SW_MINIMIZE); }),
            Hit::Max => toggle_max(h),
            Hit::Close => close(h),
            Hit::Runtime => open_outside("https://go.microsoft.com/fwlink/p/?LinkId=2124703"),
            _ => {}
        }
    }
    fn dropped(&mut self, h: isize, t: u32, x: i32, y: i32) {
        if !self.tabs.contains_key(&t) { return; }
        let mut p = POINT { x, y };
        unsafe { let _ = ClientToScreen(hw(h), &mut p); }
        if client(h).contains(x as f32, y as f32) {
            let Some(w) = self.win(h) else { return };
            let over = layout(self, w).panes.iter().find(|(_, r)| r.contains(x as f32, y as f32)).map(|(t, _)| *t);
            // Dropped on its own page, it goes beside the tab used before it.
            let other = over.and_then(|o| if o != t { Some(o) } else { self.row(self.win(h)?).into_iter().filter(|x| *x != t && !self.tabs[x].url.is_empty()).max_by_key(|x| self.tabs[x].seen) });
            if let Some(o) = other { self.join(o, t) } else { self.dirty() }
            return;
        }
        let under = unsafe { GetAncestor(WindowFromPoint(p), GA_ROOT) }.0 as isize;
        if self.wins.iter().any(|w| w.id == under && !w.popup) && under != h { self.move_tab(t, under, None); self.activate(t); raise(under) } else { self.to_window(t, Some((p.x, p.y))) }
    }
    fn double(&mut self, h: isize, x: i32, y: i32) {
        match self.hit(h, x, y) {
            Some(Hit::Tab(t)) => match &*s(K::DBL_CLICK) { "rename" => self.rename(t), "pin" => self.pin(t), "close" => self.close_tab(t), "reload" => self.run(Cmd::Reload), _ => {} },
            Some(_) => self.pressed(h, x, y),
            None => {}
        }
    }
    fn wheel(&mut self, h: isize, x: i32, y: i32, by: i32) {
        let Some(w) = self.win(h) else { return };
        if !layout(self, w).column.contains(x as f32, y as f32) { return; }
        if b(K::WHEEL_SWITCH) { return self.run(if by > 0 { Cmd::PrevTab } else { Cmd::NextTab }); }
        let step = by as f32 / 120.0 * 3.0 * (i(K::ROW_H) as f32) * dpi(h) as f32 / 96.0;
        if let Some(w) = self.win_mut(h) { w.scroll -= step; w.scroll = w.scroll.max(0.0); }
        self.repaint(h);
    }
}
fn toggle_max(h: isize) { later(move || unsafe { let _ = ShowWindow(hw(h), if IsZoomed(hw(h)).as_bool() { SW_RESTORE } else { SW_MAXIMIZE }); }) }

pub(crate) enum Item { Line, Row(String, Box<dyn FnOnce(&mut App)>), Sub(String, Vec<Item>) }
pub(crate) fn row(t: &str, f: impl FnOnce(&mut App) + 'static) -> Item { Item::Row(t.to_string(), Box::new(f)) }

/// Shows a menu and runs what was picked: at the pointer, or at a place in the window.
pub(crate) fn menu(h: isize, items: Vec<Item>, at: Option<(i32, i32)>) {
    fn fill(m: HMENU, items: Vec<Item>, leaves: &mut Vec<Box<dyn FnOnce(&mut App)>>) {
        for x in items {
            let _ = unsafe { match x {
                Item::Line => AppendMenuW(m, MF_SEPARATOR, 0, None),
                Item::Row(t, f) => { leaves.push(f); AppendMenuW(m, MF_STRING, leaves.len(), &HSTRING::from(t)) }
                Item::Sub(t, inner) => { let Ok(sub) = CreatePopupMenu() else { continue }; fill(sub, inner, leaves); AppendMenuW(m, MF_POPUP, sub.0 as usize, &HSTRING::from(t)) }
            } };
        }
    }
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let mut leaves = vec![];
        fill(m, items, &mut leaves);
        let mut p = POINT::default();
        match at { Some((x, y)) => { p = POINT { x, y }; let _ = ClientToScreen(hw(h), &mut p); } None => { let _ = GetCursorPos(&mut p); } }
        let _ = SetForegroundWindow(hw(h));
        let got = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, hw(h), None).0 as usize;
        // Takes the menus inside it along.
        let _ = DestroyMenu(m);
        if let Some(f) = got.checked_sub(1).and_then(|n| leaves.into_iter().nth(n)) { app::push(app::Job::App(f)) }
    }
}
/// A bookmark's or a folder's name, as a menu wants it.
fn menu_text(t: &str) -> String {
    let mut out: String = t.chars().take(60).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if t.chars().nth(60).is_some() { out.push('…') }
    out.replace('&', "&&")
}
/// Opens a bookmark as the bookmarks page does: web addresses, files and our own pages, nothing else.
fn open_mark(a: &mut App, h: isize, url: &str, behind: bool) {
    let url = &match url.strip_prefix("search://") { Some(n) => format!("{}{n}", web::ORIGIN), None if address::is_http(url) || url.starts_with("file:") => url.to_string(), None => return };
    match a.active(h) {
        Some(t) if behind => { a.open_from(t, url, false); }
        Some(t) => { a.close_panel(); a.go(t, url) }
        None => { a.open_in_front(url); }
    }
}
/// What is right inside a folder, folders first, and so on down.
fn mark_rows(a: &App, h: isize, path: &str) -> Vec<Item> {
    let (here, folders) = bookmarks::inside(&a.own_in(h).bookmarks.list, path);
    folders.iter().map(|f| Item::Sub(menu_text(f), mark_rows(a, h, &format!("{path}/{f}")))).chain(here.into_iter().map(|n| mark_row(a, h, n))).collect()
}
fn mark_row(a: &App, h: isize, n: usize) -> Item {
    let b = &a.own_in(h).bookmarks.list[n];
    let u = b.url.clone();
    row(&menu_text(&b.title), move |a| open_mark(a, h, &u, false))
}
/// The menu under a folder of the bookmark bar, or under the button for what didn't fit.
fn marks_menu(h: isize, hit: Hit) {
    let Some((items, at)) = with(|a| {
        let l = layout(a, a.win(h)?);
        let r = l.cells.iter().find(|(x, _)| *x == hit)?.1;
        let (tops, folders) = bookmarks::bar(&a.own_in(h).bookmarks.list);
        let items = if let Hit::MarkFolder(n) = hit { mark_rows(a, h, folders.get(n)?) } else {
            let seen = |x: Hit| l.cells.iter().any(|(c, _)| *c == x);
            tops.iter().filter(|n| !seen(Hit::Mark(**n))).map(|n| mark_row(a, h, *n))
                .chain(folders.iter().enumerate().filter(|(n, _)| !seen(Hit::MarkFolder(*n))).map(|(_, f)| Item::Sub(menu_text(f), mark_rows(a, h, f)))).collect()
        };
        Some((items, (r.l as i32, r.b as i32)))
    }).flatten() else { return };
    menu(h, items, Some(at));
}
/// Every extension that is on, whether its icon shows or not.
fn puzzle_menu(h: isize) {
    let Some((items, at)) = with(|a| {
        let r = layout(a, a.win(h)?).cells.iter().find(|(x, _)| *x == Hit::Puzzle)?.1;
        let exts = a.exts_of(h)?;
        let mut items: Vec<Item> = exts.iter().filter(|e| e.enabled).map(|e| { let id = e.id.clone(); row(&menu_text(&e.name), move |a| a.ext_run(h, &id)) }).collect();
        if !items.is_empty() { items.push(Item::Line) }
        if exts.iter().any(|e| a.state.ext_hidden.contains(&e.id)) { items.push(row("Show hidden icons", |a| { a.state.ext_hidden.clear(); a.save_state(); for w in &a.wins { invalidate(w.id) } })) }
        items.push(row("Manage extensions", |a| a.run(Cmd::Extensions)));
        Some((items, (r.l as i32, r.b as i32)))
    }).flatten() else { return };
    menu(h, items, Some(at));
}
/// Where an extension's popup hangs from, on the screen: under its icon, or the puzzle when that is out of sight.
pub fn ext_anchor(a: &App, h: isize, id: &str) -> (i32, i32) {
    let Some(w) = a.win(h) else { return (0, 0) };
    let l = layout(a, w);
    let n = a.exts_of(h).and_then(|e| e.iter().position(|e| e.id == id));
    let cell = |x: Hit| l.cells.iter().find(|(c, _)| *c == x).map(|(_, r)| *r);
    let r = n.and_then(|n| cell(Hit::Ext(n))).or_else(|| cell(Hit::Puzzle)).unwrap_or(Rect { l: l.page.r, r: l.page.r, t: l.page.t, b: l.page.t });
    let mut p = POINT { x: r.r as i32, y: (r.b + 2.0 * dpi(h) as f32 / 96.0) as i32 };
    unsafe { let _ = ClientToScreen(hw(h), &mut p); }
    (p.x, p.y)
}
fn context(h: isize, x: i32, y: i32) {
    let Some(items) = with(|a| -> Option<Vec<Item>> {
        Some(match a.hit(h, x, y)? {
            Hit::Tab(t) | Hit::CloseTab(t) | Hit::Sound(t) => {
                let tab = &a.tabs[&t];
                let act = a.active(h);
                let mut v = vec![];
                if !tab.url.is_empty() {
                    let u = tab.url.clone();
                    v.push(row(if tab.pinned { "Unpin" } else { "Pin" }, move |a| a.pin(t)));
                    v.push(row("Rename…", move |a| a.rename(t)));
                    v.push(row("Duplicate", move |a| { a.open_from(t, &u, true); }));
                    let u = tab.url.clone();
                    v.push(row("Copy address", move |_| copy(&App::shown_url(&u))));
                    v.push(Item::Line);
                    if let Some(o) = act.filter(|o| *o != t) { v.push(row("Open beside this page", move |a| a.join(o, t))) }
                    if a.panes(h).0.len() > 1 && a.panes(h).0.contains(&t) { v.push(row("Separate from split view", move |a| { if let Some(w) = a.win_mut(h) { w.unsplit(t) } a.wake_panes(h) })) }
                    v.push(row("Move to a new window", move |a| a.to_window(t, None)));
                    for s in a.spaces.iter().filter(|s| s.id != tab.space) { let id = s.id; v.push(row(&format!("Move to {}", s.name.replace('&', "&&")), move |a| to_space(a, t, id))) }
                    v.push(row(if tab.muted { "Unmute" } else { "Mute" }, move |a| a.mute(t)));
                    v.push(row("Put to sleep", move |a| a.put_away(t)));
                    v.push(Item::Line);
                }
                v.push(row("Close", move |a| a.close_tab(t)));
                v.push(row("Close other tabs", move |a| { a.activate(t); a.run(Cmd::CloseOthers) }));
                v.push(row("Close tabs after this one", move |a| { a.activate(t); a.run(Cmd::CloseAfter) }));
                v
            }
            Hit::Space(id) => {
                let mut v = vec![row("Rename…", move |a| a.rename_space(id))];
                if a.can_own(id) { v.push(row("Give it its own sign-ins, bookmarks and history…", move |a| a.own_profile(id))) }
                v.push(Item::Line);
                v.push(row("New profile…", |a| a.new_profile()));
                if a.removal_text(id).is_some() { v.push(row("Remove profile…", move |a| a.ask_remove(id))) }
                v
            }
            Hit::Mark(n) => {
                let u = a.own_in(h).bookmarks.list.get(n)?.url.clone();
                let (edit, gone) = (u.clone(), u.clone());
                vec![row("Open in new tab", move |a| open_mark(a, h, &u, true)), row("Edit…", move |a| a.internal(&format!("bookmarks#edit={}", address::encode(&edit)))),
                    row("Remove", move |a| { a.own_in_mut(h).bookmarks.remove(&gone); a.marks_changed() })]
            }
            Hit::Ext(n) => {
                let e = a.exts_of(h)?.get(n)?;
                let (hide, gone, ask) = (e.id.clone(), e.id.clone(), format!("Remove {}?", e.name));
                let mut v = vec![];
                if !e.options.is_empty() { let u = format!("chrome-extension://{}/{}", e.id, e.options); v.push(row("Options", move |a| if let Some(t) = a.active(h) { a.open_from(t, &u, true); })) }
                v.push(row("Hide icon", move |a| { a.state.ext_hidden.insert(hide); a.save_state(); for w in &a.wins { invalidate(w.id) } }));
                v.push(row("Remove…", move |_| later(move || if confirm(h, &ask) { post(move |a| a.ext_remove(h, gone)) })));
                v
            }
            Hit::Address => vec![row("Copy address", |a| a.run(Cmd::CopyAddress)), row("Paste and go", |a| a.run(Cmd::PasteGo))],
            _ => {
                let has = !a.closed.is_empty();
                let mut v = vec![row("New tab", move |a| a.new_tab(h, false)), row("New private tab", move |a| a.new_tab(h, true)), row("New window", |a| a.run(Cmd::NewWindow)), row("New profile…", |a| a.new_profile())];
                if has { v.push(row("Reopen closed tab", |a| a.run(Cmd::Reopen))) }
                v.push(Item::Line);
                v.push(row("Tabs across the top or down the side", |a| a.run(Cmd::ToggleTop)));
                v.push(row("Show or hide the toolbar", |a| a.run(Cmd::ToggleBar)));
                v.push(row("Show or hide the bookmark bar", |a| a.run(Cmd::ToggleMarks)));
                v.push(row("Extensions", |a| a.run(Cmd::Extensions)));
                v.push(row("Settings", |a| a.run(Cmd::Settings)));
                v
            }
        })
    }).flatten() else { return };
    menu(h, items, None);
}
fn to_space(a: &mut App, t: u32, id: u32) {
    let Some(h) = a.tabs.get(&t).map(|t| t.win) else { return };
    let was = a.active(h) == Some(t);
    let next = a.win(h).map(|w| a.row(w)).unwrap_or_default().into_iter().find(|x| *x != t);
    if let Some(w) = a.win_mut(h) { w.unsplit(t); w.active.retain(|_, x| *x != t); w.active.insert(id, t); }
    if let Some(tab) = a.tabs.get_mut(&t) {
        tab.space = id;
        // The other space may have its own cookies, and a page can't change them while open.
        if let Some(v) = tab.view.take() { v.close() }
    }
    if was { match next { Some(n) => a.activate(n), None => a.new_tab(h, false) } }
    a.repaint(h);
    a.dirty();
}

fn xy(l: LPARAM) -> (i32, i32) { ((l.0 & 0xffff) as i16 as i32, ((l.0 >> 16) & 0xffff) as i16 as i32) }
fn to_client(h: HWND, l: LPARAM) -> (i32, i32) { let (x, y) = xy(l); let mut p = POINT { x, y }; unsafe { let _ = ScreenToClient(h, &mut p); } (p.x, p.y) }

unsafe extern "system" fn proc(hwnd: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let h = hwnd.0 as isize;
    let zero = LRESULT(0);
    if matches!(m, WM_SIZE | WM_MOVE | WM_DPICHANGED | WM_LBUTTONDOWN | WM_NCLBUTTONDOWN) { crate::card::close() }
    match m {
        WM_NCCALCSIZE if wp.0 != 0 => {
            let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
            let top = p.rgrc[0].top;
            if GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_CAPTION.0 as isize != WS_CAPTION.0 as isize { return zero; }
            let r = DefWindowProcW(hwnd, m, wp, lp);
            // Windows keeps its borders at the sides and foot, which gives the shadow and the edges to drag. The top is ours.
            let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
            p.rgrc[0].top = top + if IsZoomed(hwnd).as_bool() { let d = GetDpiForWindow(hwnd); GetSystemMetricsForDpi(SM_CYSIZEFRAME, d) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, d) } else { 0 };
            r
        }
        WM_NCHITTEST => {
            let r = DefWindowProcW(hwnd, m, wp, lp);
            if r.0 != HTCLIENT as isize { return r; }
            let (x, y) = to_client(hwnd, lp);
            let full = GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_CAPTION.0 as isize != WS_CAPTION.0 as isize;
            if !full && !IsZoomed(hwnd).as_bool() && y < (5 * GetDpiForWindow(hwnd) as i32) / 96 { return LRESULT(HTTOP as isize); }
            LRESULT(match with(|a| a.hit(h, x, y)).flatten() { Some(Hit::Frame) if !full => HTCAPTION, Some(Hit::Max) => HTMAXBUTTON, _ => HTCLIENT } as isize)
        }
        // Over Maximise the pointer counts as outside the client area, so Windows 11 can offer its layouts.
        WM_NCMOUSEMOVE => { let (x, y) = to_client(hwnd, lp); with(|a| a.hovered(h, x, y)); track(hwnd, true); DefWindowProcW(hwnd, m, wp, lp) }
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wp.0 == HTMAXBUTTON as usize => zero,
        WM_NCLBUTTONUP if wp.0 == HTMAXBUTTON as usize => { toggle_max(h); zero }
        WM_NCRBUTTONUP if wp.0 == HTCAPTION as usize => { let (x, y) = to_client(hwnd, lp); later(move || context(h, x, y)); zero }
        WM_MOUSEMOVE => {
            let (x, y) = xy(lp);
            track(hwnd, false);
            post(move |a| { if a.win(h).is_some_and(|w| w.press.is_some()) { a.dragged(h, x, y) } a.hovered(h, x, y) });
            zero
        }
        WM_MOUSELEAVE | WM_NCMOUSELEAVE => { post(move |a| if let Some(w) = a.win_mut(h) { w.tracking = false; if w.hover.take().is_some() { a.repaint(h) } }); zero }
        WM_LBUTTONDOWN => { let (x, y) = xy(lp); SetCapture(hwnd); post(move |a| a.pressed(h, x, y)); zero }
        // In this order: letting go of the pointer is itself announced, and that forgets the press.
        WM_LBUTTONUP => { let (x, y) = xy(lp); post(move |a| a.released(h, x, y)); let _ = ReleaseCapture(); zero }
        WM_LBUTTONDBLCLK => { let (x, y) = xy(lp); SetCapture(hwnd); post(move |a| a.double(h, x, y)); zero }
        WM_CAPTURECHANGED => { post(move |a| if let Some(w) = a.win_mut(h) { w.press = None; w.drag = None }); zero }
        WM_MBUTTONUP => { let (x, y) = xy(lp); post(move |a| match a.hit(h, x, y) { Some(Hit::Tab(t) | Hit::CloseTab(t)) if b(K::MIDDLE_CLOSE) => a.close_tab(t), Some(Hit::Site(n)) => if let (Some(t), Some((u, _))) = (a.active(h), a.own_in(h).top.get(n).cloned()) { a.open_from(t, &u, false); },
            Some(Hit::Mark(n)) => if let Some(u) = a.own_in(h).bookmarks.list.get(n).map(|b| b.url.clone()) { open_mark(a, h, &u, true) }, _ => {} }); zero }
        WM_RBUTTONUP => { let (x, y) = xy(lp); later(move || context(h, x, y)); zero }
        WM_XBUTTONUP => { let c = if (wp.0 >> 16) & 1 != 0 { Cmd::Back } else { Cmd::Forward }; post(move |a| a.run(c)); LRESULT(1) }
        WM_MOUSEWHEEL => { let (x, y) = to_client(hwnd, lp); let by = (wp.0 >> 16) as i16 as i32; post(move |a| a.wheel(h, x, y, by)); zero }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(f) = web::key_action(wp.0 as u16) { app::push(app::Job::App(f)); return zero; }
            DefWindowProcW(hwnd, m, wp, lp)
        }
        WM_SYSCHAR => zero,
        WM_CHAR => {
            // Typing over a blank tab goes to its field.
            if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) { post(move |a| if a.panel.is_none() && a.current().is_some_and(|t| a.tabs[&t].url.is_empty()) { a.open_address(true); crate::panel::set_text(&c.to_string()) }) }
            zero
        }
        WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = ScreenToClient(hwnd, &mut p);
            let c = match with(|a| a.hit(h, p.x, p.y)).flatten() { Some(Hit::SideEdge | Hit::Divider(_)) => IDC_SIZEWE, Some(Hit::Address | Hit::Field(_)) => IDC_IBEAM, _ => IDC_ARROW };
            if let Ok(c) = LoadCursorW(None, c) { SetCursor(Some(c)); }
            LRESULT(1)
        }
        WM_TIMER if wp.0 == FRAME => { let _ = KillTimer(Some(hwnd), FRAME); post(move |a| a.frame(h)); zero }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => { paint(h); zero }
        WM_SIZE => { post(move |a| { if let Some(w) = a.win_mut(h) { w.motion.snap = true } a.popup_shut_for(h); a.place(h); a.panel_follow(h); a.sweeping(); a.repaint(h) }); zero }
        WM_MOVE => { post(move |a| { a.popup_shut_for(h); a.panel_follow(h); a.place_previews(h); for t in a.tabs.values().filter(|t| t.win == h) { if let Some(v) = &t.view { if v.shown { let _ = v.ctl.NotifyParentWindowPositionChanged(); } } } }); zero }
        WM_EXITSIZEMOVE => { post(|a| a.dirty()); zero }
        WM_GETMINMAXINFO => { let p = &mut *(lp.0 as *mut MINMAXINFO); let d = GetDpiForWindow(hwnd).max(96) as i32; p.ptMinTrackSize = POINT { x: 380 * d / 96, y: 260 * d / 96 }; zero }
        WM_DPICHANGED => {
            let r = *(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            post(move |a| { a.popup_shut_for(h); a.place(h); a.repaint(h) });
            zero
        }
        WM_ACTIVATE => {
            if wp.0 & 0xffff != 0 { let n = tick(); post(move |a| if let Some(w) = a.win_mut(h) { w.used = n }) }
            DefWindowProcW(hwnd, m, wp, lp)
        }
        WM_SETFOCUS => { post(move |a| if a.panel.is_none() { if let Some(v) = a.active(h).map(|t| a.over(t)).and_then(|t| a.view(t)) { v.focus() } }); zero }
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE => { motion::forget(); post(move |a| if draw::refresh_theme() { for w in &a.wins { dress(w.id); invalidate(w.id) } for t in a.tabs.values() { if let Some(v) = &t.view { v.apply() } } }); DefWindowProcW(hwnd, m, wp, lp) }
        WM_CLOSE => { close(h); zero }
        WM_ENDSESSION => { if wp.0 != 0 { with(|a| { a.save_session(); a.downloads.save() }); store::flush(); } zero }
        _ => DefWindowProcW(hwnd, m, wp, lp),
    }
}
fn track(hwnd: HWND, nc: bool) {
    let need = with(|a| a.win_mut(hwnd.0 as isize).is_some_and(|w| !std::mem::replace(&mut w.tracking, true))).unwrap_or(true);
    if need { unsafe { let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | if nc { TME_NONCLIENT } else { TRACKMOUSEEVENT_FLAGS(0) }, hwndTrack: hwnd, dwHoverTime: 0 }); } }
}

// ---- Windows' own things

pub fn copy(text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(Some(app::hub())).is_err() { return; }
        let _ = EmptyClipboard();
        if let Ok(m) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let p = GlobalLock(m) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(m);
                if SetClipboardData(13, Some(HANDLE(m.0))).is_err() { let _ = GlobalFree(Some(m)); }
            }
        }
        let _ = CloseClipboard();
    }
}
pub fn pasted() -> Option<String> {
    unsafe {
        OpenClipboard(Some(app::hub())).ok()?;
        let t = GetClipboardData(13).ok().and_then(|d| {
            let m = HGLOBAL(d.0);
            let p = GlobalLock(m) as *const u16;
            if p.is_null() { return None; }
            let most = GlobalSize(m) / 2;
            let all = std::slice::from_raw_parts(p, most.min(1 << 20));
            let t = String::from_utf16_lossy(&all[..all.iter().position(|c| *c == 0).unwrap_or(all.len())]);
            let _ = GlobalUnlock(m);
            Some(t)
        });
        let _ = CloseClipboard();
        t
    }
}
fn picked(d: &IFileDialog, h: isize) -> Option<String> {
    unsafe {
        d.Show(Some(hw(h))).ok()?;
        let p: PWSTR = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let t = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        t
    }
}
/// Asks for a file or a folder. Only with the app free: it pumps messages.
pub fn pick(h: isize, folder: bool, kind: Option<(&str, &str)>) -> Option<String> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        if folder { d.SetOptions(d.GetOptions().ok()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?; }
        let names = kind.map(|(n, x)| (HSTRING::from(n), HSTRING::from(x)));
        if let Some((n, x)) = &names { d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(n.as_ptr()), pszSpec: PCWSTR(x.as_ptr()) }]).ok()?; }
        picked(&d.cast().ok()?, h)
    }
}
pub fn save_as(h: isize, name: &str) -> Option<String> {
    unsafe {
        let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetFileName(&HSTRING::from(name)).ok()?;
        if let Some((_, ext)) = name.rsplit_once('.') { let _ = d.SetDefaultExtension(&HSTRING::from(ext)); }
        picked(&d.cast().ok()?, h)
    }
}
pub fn file_name(t: &str) -> String {
    let t: String = t.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).take(120).collect();
    let t = t.trim().trim_end_matches('.');
    if t.is_empty() { "Page".into() } else { t.into() }
}
pub fn confirm(h: isize, text: &str) -> bool { unsafe { MessageBoxW(Some(hw(h)), &HSTRING::from(text), w!("Rusearch"), MB_OKCANCEL | MB_ICONQUESTION) == IDOK } }
pub fn open_outside(what: &str) { let t = HSTRING::from(what); later(move || unsafe { ShellExecuteW(None, w!("open"), &t, None, None, SW_SHOWNORMAL); }) }
pub fn hotkey() {
    unsafe {
        let _ = UnregisterHotKey(Some(app::hub()), 1);
        if let Some(c) = crate::keys::Combo::parse(&s(K::GLOBAL_HOTKEY)).filter(|c| c.usable()) {
            let mut m = MOD_NOREPEAT;
            if c.ctrl { m |= MOD_CONTROL } if c.alt { m |= MOD_ALT } if c.shift { m |= MOD_SHIFT }
            let _ = RegisterHotKey(Some(app::hub()), 1, m, c.vk as u32);
        }
    }
}
pub fn show_in_folder(path: &str) {
    let p = HSTRING::from(path);
    later(move || unsafe { let id = ILCreateFromPathW(&p); if !id.is_null() { let _ = SHOpenFolderAndSelectItems(id, None, 0); ILFree(Some(id)); } })
}
pub fn write_user_key(key: &str, name: &str, value: &str) -> windows::core::Result<()> {
    use windows::Win32::System::Registry::*;
    let v: Vec<u16> = value.encode_utf16().chain([0]).collect();
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), REG_SZ.0, Some(v.as_ptr() as _), (v.len() * 2) as u32).ok() }
}
