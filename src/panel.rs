//! The floating field with rows under it: the address field, the tab switcher,
//! small prompts and find-in-page. One window, made once and hidden between uses.
//!
//! The text is a plain Windows edit control, so input methods, the clipboard
//! and screen readers work as everywhere else. Everything else is drawn.
//!
//! No borrow is ever held across a call that can send a message, nor while the
//! handlers run: they are free to call anything here.

use crate::draw::{self, Icon, Palette, Rect, Style};
use crate::settings::{self, K};
use std::cell::{Cell, RefCell};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Address, Switch, Prompt, Find }

/// `at` is the field itself, on the screen; rows hang below it. A height of 0 picks one.
pub struct Open<'a> { pub owner: HWND, pub at: RECT, pub dpi: u32, pub mode: Mode, pub text: &'a str, pub select_all: bool, pub hint: &'a str }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item { pub title: String, pub detail: String, pub right: String, pub icon: Option<Icon> }

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// What was typed, without a completed tail.
    Changed(String),
    /// `text` is all that shows, a completed tail included. The panel stays open.
    Enter { shift: bool, ctrl: bool, alt: bool, index: Option<usize>, text: String },
    /// The keys chose this row; -1 for none.
    Move(isize),
    /// A row was clicked: with Ctrl held, or the middle button, the flag is true. The panel stays open.
    Click(usize, bool),
    /// Closed from inside: Esc, focus lost, or the owner went away. `close()` doesn't send it.
    Closed,
}

struct Ui {
    hwnd: Cell<HWND>, edit: Cell<HWND>, owner: Cell<HWND>,
    mode: Cell<Option<Mode>>,
    at: Cell<RECT>, dpi: Cell<u32>,
    font: Cell<HFONT>, line: Cell<i32>, brush: Cell<HBRUSH>,
    pal: Cell<Palette>, tint: Cell<Option<Palette>>,
    /// No DWM corners and border: Windows 10.
    plain: Cell<bool>,
    items: RefCell<Vec<Item>>, selected: Cell<Option<usize>>, hot: Cell<Option<usize>>, pressed: Cell<Option<usize>>,
    top: Cell<usize>, shown: Cell<usize>, wheel: Cell<i32>, pointer: Cell<(i32, i32)>, tracking: Cell<bool>, born: Cell<Option<std::time::Instant>>,
    hint: RefCell<String>, note: RefCell<String>,
    /// Text we set ourselves isn't news.
    quiet: Cell<bool>,
    empty: Cell<bool>,
    /// The last change was a typed character, so a tail may follow it.
    adding: Cell<bool>, completable: Cell<bool>, composing: Cell<bool>, half: Cell<bool>,
    /// Where the completed tail starts, in UTF-16 units.
    tail: Cell<Option<i32>>,
    on_event: Cell<fn(Event)>, on_key: Cell<fn(u16) -> bool>,
}

/// The timer while it fades in.
const FADE: usize = 2;
const NONE: Palette = Palette { frame: 0, ground: 0, ink: 0, muted: 0, wash: 0, hover: 0, hairline: 0, accent: 0 };

thread_local! {
    static UI: Ui = const { Ui {
        hwnd: Cell::new(HWND(std::ptr::null_mut())), edit: Cell::new(HWND(std::ptr::null_mut())), owner: Cell::new(HWND(std::ptr::null_mut())),
        mode: Cell::new(None), at: Cell::new(RECT { left: 0, top: 0, right: 0, bottom: 0 }), dpi: Cell::new(96),
        font: Cell::new(HFONT(std::ptr::null_mut())), line: Cell::new(0), brush: Cell::new(HBRUSH(std::ptr::null_mut())),
        pal: Cell::new(NONE), tint: Cell::new(None), plain: Cell::new(false),
        items: RefCell::new(Vec::new()), selected: Cell::new(None), hot: Cell::new(None), pressed: Cell::new(None),
        top: Cell::new(0), shown: Cell::new(0), wheel: Cell::new(0), pointer: Cell::new((0, 0)), tracking: Cell::new(false),
        hint: RefCell::new(String::new()), note: RefCell::new(String::new()),
        quiet: Cell::new(false), empty: Cell::new(true), adding: Cell::new(false), completable: Cell::new(false),
        composing: Cell::new(false), half: Cell::new(false), tail: Cell::new(None), born: Cell::new(None),
        on_event: Cell::new(|_| {}), on_key: Cell::new(|_| false),
    } };
}

// ---------------------------------------------------------------- what the rest calls

pub fn on_event(f: fn(Event)) { UI.with(|u| u.on_event.set(f)) }
/// Offered every function key, and every key with Ctrl or Alt the field has no use for. True when it was taken.
pub fn on_key(f: fn(vk: u16) -> bool) { UI.with(|u| u.on_key.set(f)) }

pub fn is_open() -> Option<Mode> { UI.with(|u| u.mode.get()) }
/// The panel's window; null before the first open.
pub fn hwnd() -> HWND { UI.with(|u| u.hwnd.get()) }
/// Colours other than `Palette::now()`, such as a private window's. Lasts until changed; set it before `open`.
pub fn set_palette(p: Option<Palette>) { UI.with(|u| { u.tint.set(p); if u.mode.get().is_some() { u.colours(); u.redraw(); } }) }

pub fn open(o: &Open) {
    UI.with(|u| unsafe {
        if !u.make(o.owner) { return; }
        let hwnd = u.hwnd.get();
        if u.owner.replace(o.owner) != o.owner { SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, o.owner.0 as isize); }
        u.mode.set(Some(o.mode));
        u.dpi.set(o.dpi.clamp(48, 960));
        u.at.set(o.at);
        u.items.borrow_mut().clear();
        *u.hint.borrow_mut() = o.hint.to_string();
        u.note.borrow_mut().clear();
        for c in [&u.selected, &u.hot, &u.pressed] { c.set(None); }
        u.top.set(0);
        u.wheel.set(0);
        u.composing.set(false);
        u.half.set(false);
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        u.pointer.set((p.x, p.y));
        u.dress();
        // Sized first: the edit control scrolls for the width it has when the text arrives.
        u.layout();
        u.put_text(o.text);
        let end = u.len();
        u.select(if o.select_all { 0 } else { end }, end);
        let fresh = !IsWindowVisible(hwnd).as_bool() && crate::motion::on();
        if fresh { u.fade(0.0); u.born.set(Some(std::time::Instant::now())); SetTimer(Some(hwnd), FADE, 8, None); }
        let _ = SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        let _ = SetActiveWindow(hwnd);
        let _ = SetFocus(Some(u.edit.get()));
        u.redraw();
        let _ = UpdateWindow(hwnd);
    })
}

/// Hides it without an event, and gives the keyboard back to the owner if the panel had it.
pub fn close() { UI.with(|u| u.close(true)) }

/// The field moved: its window did, or the screen's scale changed.
pub fn place(at: RECT, dpi: u32) {
    UI.with(|u| {
        if u.mode.get().is_none() { return; }
        u.at.set(at);
        if u.dpi.replace(dpi.clamp(48, 960)) != dpi { u.dress(); }
        u.layout();
        u.redraw();
    })
}

/// The rows. The window grows or shrinks to fit, and long lists scroll.
pub fn set_items(items: Vec<Item>, selected: Option<usize>) {
    UI.with(|u| {
        if u.mode.get().is_none() { return; }
        let selected = selected.filter(|i| *i < items.len());
        let same = *u.items.borrow() == items;
        if same && u.selected.get() == selected { return; }
        let old = u.items.replace(items);
        drop(old);
        u.selected.set(selected);
        if !same { u.hot.set(None); u.pressed.set(None); u.top.set(0); }
        u.layout();
        u.reveal();
        u.redraw_rows();
    })
}

/// Offers the whole address for what is typed: the rest of it shows, selected. Does nothing
/// unless the last thing done was typing at the end.
pub fn set_complete(full: &str) {
    UI.with(|u| {
        if u.mode.get().is_none() || !u.completable.get() || u.composing.get() { return; }
        let typed = u.typed();
        let end = typed.encode_utf16().count() as i32;
        if typed.is_empty() || u.selection() != (end, end) && u.tail.get().is_none() { return; }
        let mut rest = full.chars();
        for c in typed.chars() {
            if !rest.next().is_some_and(|d| c == d || c.to_lowercase().eq(d.to_lowercase())) { u.drop_tail(end); return; }
        }
        let rest: Vec<u16> = rest.as_str().encode_utf16().filter(|c| *c >= 32).chain([0]).collect();
        u.drop_tail(end);
        if rest.len() < 2 { return; }
        let edit = u.edit.get();
        u.silently(|| unsafe {
            SendMessageW(edit, WM_SETREDRAW, Some(WPARAM(0)), None);
            SendMessageW(edit, EM_REPLACESEL, Some(WPARAM(0)), Some(LPARAM(rest.as_ptr() as isize)));
            // Backwards, so the caret and the view stay where the typing is.
            u.select(end + rest.len() as i32 - 1, end);
            SendMessageW(edit, WM_SETREDRAW, Some(WPARAM(1)), None);
            let _ = InvalidateRect(Some(edit), None, false);
        });
        u.tail.set(Some(end));
    })
}

/// All that shows, a completed tail included.
pub fn text() -> String { UI.with(|u| u.text()) }

/// Puts text in the field without an event, the caret at its end.
pub fn set_text(text: &str) {
    UI.with(|u| {
        if u.mode.get().is_none() { return; }
        u.put_text(text);
        let end = u.len();
        u.select(end, end);
    })
}

/// Small text at the field's right.
pub fn set_note(note: &str) {
    UI.with(|u| {
        if u.mode.get().is_none() || *u.note.borrow() == note { return; }
        *u.note.borrow_mut() = note.to_string();
        u.layout();
        u.redraw();
    })
}

/// Settings or Windows' colours changed: fonts, sizes and colours are read again.
pub fn refresh() {
    UI.with(|u| if u.mode.get().is_some() { u.dress(); u.layout(); u.redraw(); })
}

// ---------------------------------------------------------------- inside

fn send(e: Event) { let f = UI.with(|u| u.on_event.get()); f(e) }
fn down(k: VIRTUAL_KEY) -> bool { unsafe { GetKeyState(k.0 as i32) < 0 } }
fn bgr(c: u32) -> COLORREF { COLORREF((c & 0xff) << 16 | c & 0xff00 | c >> 16 & 0xff) }

impl Ui {
    /// A size in 96-dpi pixels, in real ones.
    fn px(&self, v: i32) -> i32 { (v * self.dpi.get() as i32 + 48) / 96 }

    fn make(&self, owner: HWND) -> bool {
        if !self.hwnd.get().is_invalid() { return true; }
        unsafe {
            let Ok(module) = GetModuleHandleW(None) else { return false };
            let class = WNDCLASSW {
                lpfnWndProc: Some(window), hInstance: module.into(), lpszClassName: w!("RusearchPanel"),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default()
            };
            RegisterClassW(&class); // fails harmlessly the second time
            let Ok(hwnd) = CreateWindowExW(WS_EX_TOOLWINDOW, w!("RusearchPanel"), w!(""), WS_POPUP | WS_CLIPCHILDREN,
                0, 0, 0, 0, Some(owner), None, Some(module.into()), None) else { return false };
            let Ok(edit) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                0, 0, 0, 0, Some(hwnd), None, Some(module.into()), None) else { let _ = DestroyWindow(hwnd); return false };
            SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(0)), None);
            let _ = SetWindowSubclass(edit, Some(field), 1, 0);
            self.hwnd.set(hwnd);
            self.edit.set(edit);
            self.owner.set(owner);
            true
        }
    }

    /// Font, colours and corners.
    fn dress(&self) {
        unsafe {
            let mut face = [0u16; 32];
            let family = draw::family();
            for (to, from) in face[..31].iter_mut().zip(family.iter().take_while(|c| **c != 0)) { *to = *from; }
            let size = self.px(settings::i(K::FONT_SZ) as i32 + 1);
            let font = CreateFontIndirectW(&LOGFONTW { lfHeight: -size, lfWeight: 400, lfCharSet: DEFAULT_CHARSET, lfQuality: CLEARTYPE_QUALITY, lfFaceName: face, ..Default::default() });
            let dc = GetDC(Some(self.edit.get()));
            let old = SelectObject(dc, font.into());
            let mut m = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut m);
            SelectObject(dc, old);
            ReleaseDC(Some(self.edit.get()), dc);
            self.line.set(m.tmHeight.max(size));
            SendMessageW(self.edit.get(), WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(0)));
            SendMessageW(self.edit.get(), EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), Some(LPARAM(0)));
            let old = self.font.replace(font);
            if !old.is_invalid() { let _ = DeleteObject(old.into()); }
        }
        self.colours();
    }

    fn colours(&self) {
        let p = self.tint.get().unwrap_or_else(Palette::now);
        self.pal.set(p);
        unsafe {
            let old = self.brush.replace(CreateSolidBrush(bgr(p.ground)));
            if !old.is_invalid() { let _ = DeleteObject(old.into()); }
            let hwnd = self.hwnd.get();
            let corner = if settings::is(K::CORNERS, "square") { DWMWCP_DONOTROUND }
                else if settings::is(K::CORNERS, "small") { DWMWCP_ROUNDSMALL } else { DWMWCP_ROUND };
            let edge = bgr(p.hairline);
            let set = |what, v: *const core::ffi::c_void| DwmSetWindowAttribute(hwnd, what, v, 4).is_ok();
            let modern = set(DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corner).cast()) && set(DWMWA_BORDER_COLOR, (&raw const edge).cast());
            self.plain.set(!modern);
            // Windows 11 gives a window with round corners its shadow; without them it has to be asked for.
            let shadow = !modern || corner == DWMWCP_DONOTROUND;
            let style = GetClassLongPtrW(hwnd, GCL_STYLE);
            let want = if shadow { style | CS_DROPSHADOW.0 as usize } else { style & !(CS_DROPSHADOW.0 as usize) };
            if want != style { SetClassLongPtrW(hwnd, GCL_STYLE, want as isize); }
        }
    }

    fn field_h(&self) -> i32 {
        let at = self.at.get();
        if at.bottom > at.top { (at.bottom - at.top).max(self.line.get() + 2) } else { self.px(40).max(self.line.get() + self.px(12)) }
    }
    fn row_h(&self) -> i32 { self.px((settings::i(K::ROW_H) as i32).max(settings::i(K::FONT_SZ) as i32 + 10)) }
    fn pad(&self) -> i32 { self.px(6) }
    fn has_icon(&self) -> bool { self.mode.get() != Some(Mode::Prompt) }

    /// Sizes the window for its rows and puts the edit control in its place.
    fn layout(&self) {
        let Some(mode) = self.mode.get() else { return };
        let (hwnd, at, field) = (self.hwnd.get(), self.at.get(), self.field_h());
        let count = self.items.borrow().len();
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            let known = GetMonitorInfoW(MonitorFromRect(&at, MONITOR_DEFAULTTONEAREST), &mut info).as_bool();
            let area = if known { info.rcWork } else { RECT { left: i32::MIN / 4, top: i32::MIN / 4, right: i32::MAX / 4, bottom: i32::MAX / 4 } };
            let width = (at.right - at.left).max(self.px(160)).min(area.right - area.left);
            let x = at.left.min(area.right - width).max(area.left);
            let y = at.top.min(area.bottom - field).max(area.top);
            let most = if mode == Mode::Address { 20 } else { 12 };
            let fits = ((area.bottom - y - field - 2 * self.pad()) / self.row_h()).max(0) as usize;
            let shown = count.min(most).min(fits);
            self.shown.set(shown);
            self.top.set(self.top.get().min(count - shown));
            let height = field + if shown > 0 { shown as i32 * self.row_h() + 2 * self.pad() } else { 0 };
            let mut now = RECT::default();
            let _ = GetWindowRect(hwnd, &mut now);
            if now != (RECT { left: x, top: y, right: x + width, bottom: y + height }) {
                let _ = SetWindowPos(hwnd, None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
            }
            let left = if self.has_icon() { self.px(38) } else { self.px(14) };
            let note = self.note_w();
            let right = width - self.px(14) - if note > 0 { note + self.px(10) } else { 0 };
            let line = self.line.get();
            let _ = SetWindowPos(self.edit.get(), None, left, (field - line) / 2, (right - left).max(1), line, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    fn small(&self) -> f32 { self.px((settings::i(K::FONT_SZ) as i32 - 1).max(9)) as f32 }
    fn note_w(&self) -> i32 {
        let note = self.note.borrow();
        if note.is_empty() { 0 } else { draw::measure(&note, &Style::new(self.small(), 0)) as i32 + 1 }
    }

    fn row_rect(&self, i: usize) -> Option<RECT> {
        let n = i.checked_sub(self.top.get()).filter(|n| *n < self.shown.get())? as i32;
        let mut r = RECT::default();
        unsafe { GetClientRect(self.hwnd.get(), &mut r).ok()? };
        let (p, h, top) = (self.pad(), self.row_h(), self.field_h());
        Some(RECT { left: p, top: top + p + n * h, right: r.right - p, bottom: top + p + (n + 1) * h })
    }
    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let n = usize::try_from((y - self.field_h() - self.pad()).div_euclid(self.row_h())).ok()?;
        let i = self.top.get() + n;
        self.row_rect(i).filter(|r| x >= r.left && x < r.right).map(|_| i)
    }
    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd.get()), None, false);
            let _ = InvalidateRect(Some(self.edit.get()), None, true);
        }
    }
    fn redraw_rows(&self) {
        unsafe {
            let mut r = RECT::default();
            let _ = GetClientRect(self.hwnd.get(), &mut r);
            r.top = self.field_h() - 1;
            let _ = InvalidateRect(Some(self.hwnd.get()), Some(&r), false);
            // At once: a window that just grew would otherwise show a blank for a frame.
            let _ = UpdateWindow(self.hwnd.get());
        }
    }
    fn redraw_row(&self, i: Option<usize>) {
        if let Some(r) = i.and_then(|i| self.row_rect(i)) { unsafe { let _ = InvalidateRect(Some(self.hwnd.get()), Some(&r), false); } }
    }

    fn scroll(&self, top: usize) {
        let top = top.min(self.items.borrow().len().saturating_sub(self.shown.get()));
        if self.top.replace(top) != top { self.redraw_rows(); }
    }
    fn reveal(&self) {
        let (Some(i), shown) = (self.selected.get(), self.shown.get().max(1)) else { return };
        let top = self.top.get();
        self.scroll(if i < top { i } else if i >= top + shown { i + 1 - shown } else { top });
    }
    /// By the keys. Single steps go round the ends; pages stop there.
    fn step(&self, by: isize) -> Option<Event> {
        let n = self.items.borrow().len() as isize;
        if n == 0 { return None; }
        let to = match self.selected.get() {
            None => if by > 0 { 0 } else { n - 1 },
            Some(i) if by.abs() == 1 => (i as isize + by).rem_euclid(n),
            Some(i) => (i as isize + by).clamp(0, n - 1),
        };
        let old = self.selected.replace(Some(to as usize));
        if old == Some(to as usize) { return None; }
        self.reveal();
        self.redraw_row(old);
        self.redraw_row(Some(to as usize));
        Some(Event::Move(to))
    }

    // the text

    fn len(&self) -> i32 { unsafe { GetWindowTextLengthW(self.edit.get()) } }
    fn units(&self) -> Vec<u16> {
        unsafe {
            if self.edit.get().is_invalid() { return vec![]; }
            let mut b = vec![0u16; self.len() as usize + 1];
            let n = GetWindowTextW(self.edit.get(), &mut b);
            b.truncate(n.max(0) as usize);
            b
        }
    }
    fn text(&self) -> String { String::from_utf16_lossy(&self.units()) }
    fn typed(&self) -> String {
        let mut b = self.units();
        if let Some(t) = self.tail.get() { b.truncate(t as usize); }
        String::from_utf16_lossy(&b)
    }
    fn silently(&self, f: impl FnOnce()) { let was = self.quiet.replace(true); f(); self.quiet.set(was); }
    fn put_text(&self, text: &str) {
        let t: Vec<u16> = text.chars().filter(|c| !c.is_control()).collect::<String>().encode_utf16().chain([0]).collect();
        self.tail.set(None);
        self.completable.set(false);
        self.silently(|| unsafe { let _ = SetWindowTextW(self.edit.get(), PCWSTR(t.as_ptr())); });
        self.empty.set(t.len() == 1);
        unsafe { let _ = InvalidateRect(Some(self.edit.get()), None, true); }
    }
    fn selection(&self) -> (i32, i32) {
        let (mut a, mut b) = (0u32, 0u32);
        unsafe { SendMessageW(self.edit.get(), EM_GETSEL, Some(WPARAM(&raw mut a as usize)), Some(LPARAM(&raw mut b as isize))) };
        (a as i32, b as i32)
    }
    fn select(&self, anchor: i32, caret: i32) {
        unsafe {
            SendMessageW(self.edit.get(), EM_SETSEL, Some(WPARAM(anchor as usize)), Some(LPARAM(caret as isize)));
            SendMessageW(self.edit.get(), EM_SCROLLCARET, None, None);
        }
    }
    fn replace(&self, with: &str) {
        let t: Vec<u16> = with.encode_utf16().chain([0]).collect();
        unsafe { SendMessageW(self.edit.get(), EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(t.as_ptr() as isize))) };
    }
    fn drop_tail(&self, end: i32) {
        if self.tail.take().is_none() { return; }
        self.silently(|| { self.select(end, i32::MAX); self.replace(""); });
    }
    /// Ctrl+Backspace, which the edit control only knows how to print a box for.
    fn erase_word(&self) {
        let (a, b) = self.selection();
        if a == b {
            let t = self.units();
            let word = |i: usize| char::from_u32(t[i] as u32).is_none_or(char::is_alphanumeric);
            let mut i = (a as usize).min(t.len());
            while i > 0 && !word(i - 1) { i -= 1; }
            while i > 0 && word(i - 1) { i -= 1; }
            if i as i32 == a { return; }
            self.select(i as i32, a);
        }
        self.replace("");
    }

    /// EN_CHANGE.
    fn changed(&self) -> Option<Event> {
        let empty = self.len() == 0;
        // The hint is drawn over the edit control, which doesn't know to wipe it.
        if self.empty.replace(empty) != empty { unsafe { let _ = InvalidateRect(Some(self.edit.get()), None, true); } }
        if self.quiet.get() || self.half.get() || self.mode.get().is_none() { return None; }
        self.tail.set(None);
        self.completable.set(self.adding.get() && !self.composing.get());
        Some(Event::Changed(self.text()))
    }

    fn close(&self, give_back: bool) {
        if self.mode.take().is_none() { return; }
        unsafe {
            let (hwnd, owner) = (self.hwnd.get(), self.owner.get());
            if GetCapture() == hwnd { let _ = ReleaseCapture(); }
            // Before hiding, or Windows picks whichever window it likes.
            if give_back && GetActiveWindow() == hwnd && !owner.is_invalid() { let _ = SetActiveWindow(owner); }
            let _ = ShowWindow(hwnd, SW_HIDE);
            // Opened again from the owner's own activation handler.
            if self.mode.get().is_some() { let _ = ShowWindow(hwnd, SW_SHOW); return; }
        }
        self.put_text("");
        self.items.take();
        self.hint.take();
        self.note.take();
        draw::trim();
    }

    /// Comes in over a moment. Layered only while it does.
    fn fade(&self, f: f32) {
        let hwnd = self.hwnd.get();
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let layered = WS_EX_LAYERED.0 as isize;
            if f >= 1.0 {
                self.born.set(None);
                let _ = KillTimer(Some(hwnd), FADE);
                if style & layered != 0 { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !layered); self.redraw(); }
                return;
            }
            if style & layered == 0 { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | layered); }
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), (crate::motion::ease(f) * 255.0) as u8, LWA_ALPHA);
        }
    }

    fn dismiss(&self, give_back: bool) {
        if self.mode.get().is_none() { return; }
        self.close(give_back);
        send(Event::Closed);
    }

    fn draw(&self) {
        let (p, field, pad) = (self.pal.get(), self.field_h() as f32, self.pad() as f32);
        let mut client = RECT::default();
        unsafe { let _ = GetClientRect(self.hwnd.get(), &mut client); }
        let all = Rect::from(client);
        let k = self.dpi.get() as f32 / 96.0;
        let line = k.floor().max(1.0);
        let (size, small) = (self.px(settings::i(K::FONT_SZ) as i32) as f32, self.small());
        draw::paint(self.hwnd.get(), |c, dirty| {
            c.fill(dirty.into(), p.ground);
            let glyph = |icon, left: f32, top: f32, h: f32, color| c.icon(icon, Rect::new(left, top, left + 16.0 * k, top + h).center((16.0 * k).round(), (16.0 * k).round()), color, 1.3 * k);
            if self.has_icon() { glyph(if self.mode.get() == Some(Mode::Switch) { Icon::Tab } else { Icon::Search }, 14.0 * k, 0.0, field, p.muted); }
            let note = self.note.borrow();
            if !note.is_empty() { c.text(&note, Rect::new(14.0 * k, 0.0, all.r - 14.0 * k, field), &Style::new(small, p.muted).align(draw::Align::End)); }
            let items = self.items.borrow();
            let (top, shown) = (self.top.get(), self.shown.get());
            if shown > 0 { c.fill(Rect::new(0.0, field - line, all.r, field), p.hairline); }
            for (i, item) in items.iter().enumerate().skip(top).take(shown) {
                let Some(r) = self.row_rect(i).map(Rect::from) else { continue };
                if !c.sees(r) { continue; }
                let radius = (settings::i(K::RADIUS) as f32 * k).min(r.h() / 2.0);
                if self.selected.get() == Some(i) { c.round(r, radius, p.ink, 0.07) }
                else if self.hot.get() == Some(i) { c.round(r, radius, p.ink, 0.035) }
                let gap = 10.0 * k;
                let mut left = pad + 8.0 * k;
                if let Some(icon) = item.icon { glyph(icon, left, r.t, r.h(), p.muted); }
                if self.has_icon() || item.icon.is_some() { left += 24.0 * k; }
                let mut right = r.r - gap;
                if !item.right.is_empty() {
                    let s = Style::new(small, p.muted).align(draw::Align::End);
                    let w = draw::measure(&item.right, &s).min((right - left) * 0.4);
                    c.text(&item.right, Rect::new(right - w, r.t, right, r.b), &s);
                    right -= w + gap;
                }
                let s = Style::new(size, p.ink);
                let w = if item.detail.is_empty() { right - left } else {
                    // What the title doesn't need goes to the detail, which keeps a third if it needs it.
                    let detail = draw::measure(&item.detail, &Style::new(small, 0));
                    draw::measure(&item.title, &s).min((right - left - gap - detail).max((right - left) * 0.66))
                };
                c.text(&item.title, Rect::new(left, r.t, left + w + 1.0, r.b), &s);
                if !item.detail.is_empty() {
                    let x = if item.title.is_empty() { left } else { left + w + gap };
                    c.text(&item.detail, Rect::new(x, r.t, right, r.b), &Style::new(small, p.muted));
                }
            }
            if items.len() > shown && shown > 0 {
                let track = Rect::new(all.r - 4.0 * k, field + pad, all.r - 1.5 * k, all.b - pad);
                let h = (track.h() * shown as f32 / items.len() as f32).max(16.0 * k);
                let y = track.t + (track.h() - h) * top as f32 / (items.len() - shown) as f32;
                c.round(Rect::new(track.l, y, track.r, y + h), 2.0 * k, p.muted, 0.6);
            }
            if self.plain.get() { c.stroke_round(all, 0.0, p.hairline, 1.0, line); }
        });
    }

    /// The hint, over the empty edit control.
    fn draw_hint(&self) {
        let hint = self.hint.borrow();
        if !self.empty.get() || hint.is_empty() || self.composing.get() { return; }
        let edit = self.edit.get();
        let mut t: Vec<u16> = hint.encode_utf16().collect();
        unsafe {
            let _ = HideCaret(Some(edit));
            let dc = GetDC(Some(edit));
            let old = SelectObject(dc, self.font.get().into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, bgr(self.pal.get().muted));
            let mut r = RECT::default();
            let _ = GetClientRect(edit, &mut r);
            DrawTextW(dc, &mut t, &mut r, DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS | DT_LEFT | DT_TOP);
            SelectObject(dc, old);
            ReleaseDC(Some(edit), dc);
            let _ = ShowCaret(Some(edit));
        }
    }

    fn wheel(&self, delta: i32) {
        let sum = self.wheel.get() + delta * 3;
        let rows = sum / 120;
        self.wheel.set(sum - rows * 120);
        if rows != 0 {
            self.scroll((self.top.get() as i64 - rows as i64).max(0) as usize);
            let mut p = POINT::default();
            unsafe { let _ = GetCursorPos(&mut p); let _ = ScreenToClient(self.hwnd.get(), &mut p); }
            self.hover(self.row_at(p.x, p.y));
        }
    }
    fn hover(&self, i: Option<usize>) {
        let old = self.hot.replace(i);
        if old != i { self.redraw_row(old); self.redraw_row(i); }
    }
}

/// Text from the clipboard, made to fit one line. The edit control would stop at the first line's end.
fn pasted(owner: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(Some(owner)).ok()?;
        let text = GetClipboardData(13 /* CF_UNICODETEXT */).ok().and_then(|h| {
            let g = HGLOBAL(h.0);
            let at = GlobalLock(g) as *const u16;
            if at.is_null() { return None; }
            let all = std::slice::from_raw_parts(at, (GlobalSize(g) / 2).min(1 << 20));
            let end = all.iter().position(|c| *c == 0).unwrap_or(all.len());
            let t = String::from_utf16_lossy(&all[..end]);
            let _ = GlobalUnlock(g);
            Some(t)
        });
        let _ = CloseClipboard();
        text.map(|t| one_line(&t))
    }
}

/// An address broken over lines is joined; words keep a space between them.
pub(crate) fn one_line(t: &str) -> String {
    let t = t.trim_matches(['\r', '\n']);
    if !t.contains(['\r', '\n']) { return t.replace(|c: char| c.is_control(), " "); }
    let lines: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let address = lines.first().is_some_and(|l| l.contains("://")) && !lines.iter().any(|l| l.contains(char::is_whitespace));
    lines.join(if address { "" } else { " " }).replace(|c: char| c.is_control(), " ")
}

extern "system" fn window(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let xy = || (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    UI.with(|u| unsafe {
        match msg {
            WM_PAINT => u.draw(),
            WM_ERASEBKGND => return LRESULT(1),
            WM_TIMER if wp.0 == FADE => u.fade(u.born.get().map_or(1.0, |b| b.elapsed().as_secs_f32() / crate::motion::secs(120.0))),
            WM_CTLCOLOREDIT => {
                let (dc, p) = (HDC(wp.0 as *mut _), u.pal.get());
                SetTextColor(dc, bgr(p.ink));
                SetBkColor(dc, bgr(p.ground));
                return LRESULT(u.brush.get().0 as isize);
            }
            WM_COMMAND if lp.0 == u.edit.get().0 as isize && (wp.0 >> 16) as u32 == EN_CHANGE => if let Some(e) = u.changed() { send(e) },
            WM_SETFOCUS => { let _ = SetFocus(Some(u.edit.get())); }
            WM_NCACTIVATE => {
                // The window behind keeps the look of the one in use.
                if wp.0 != 0 && u.mode.get().is_some() { SendMessageW(u.owner.get(), WM_NCACTIVATE, Some(WPARAM(1)), None); }
                return LRESULT(1);
            }
            WM_ACTIVATE if wp.0 & 0xffff == WA_INACTIVE as usize => {
                let owner = u.owner.get();
                // It only looked active on our account.
                if lp.0 != owner.0 as isize && !owner.is_invalid() { SendMessageW(owner, WM_NCACTIVATE, Some(WPARAM(0)), None); }
                if u.mode.get().is_some_and(|m| m != Mode::Find) { u.dismiss(false) }
            }
            WM_MOUSEMOVE => {
                let (x, y) = xy();
                let mut p = POINT { x, y };
                let _ = ClientToScreen(hwnd, &mut p);
                // Windows repeats the last position when a window appears under a still pointer.
                if u.pointer.replace((p.x, p.y)) != (p.x, p.y) { u.hover(u.row_at(x, y)); }
                if !u.tracking.replace(true) {
                    let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 });
                }
            }
            WM_MOUSELEAVE => { u.tracking.set(false); u.hover(None); }
            WM_LBUTTONDOWN | WM_MBUTTONDOWN => {
                let (x, y) = xy();
                u.pressed.set(u.row_at(x, y));
                let _ = SetFocus(Some(u.edit.get()));
                if u.pressed.get().is_some() { SetCapture(hwnd); }
                else if y < u.field_h() { let end = if x < u.px(38) { 0 } else { u.len() }; u.select(end, end); }
            }
            WM_LBUTTONUP | WM_MBUTTONUP => {
                let (x, y) = xy();
                let was = u.pressed.take();
                if GetCapture() == hwnd { let _ = ReleaseCapture(); }
                if let Some(i) = was.filter(|i| u.row_at(x, y) == Some(*i)) { send(Event::Click(i, msg == WM_MBUTTONUP || down(VK_CONTROL))); }
            }
            WM_MOUSEWHEEL => u.wheel((wp.0 >> 16) as i16 as i32),
            WM_CLOSE => u.dismiss(true),
            // Alt on its own would look for a menu, and take the keyboard with it.
            WM_SYSCOMMAND if wp.0 & 0xfff0 == SC_KEYMENU as usize => {}
            WM_NCDESTROY => {
                // Only ever with its owner.
                let was = u.mode.take();
                u.hwnd.set(HWND::default());
                u.edit.set(HWND::default());
                u.owner.set(HWND::default());
                let (font, brush) = (u.font.replace(HFONT::default()), u.brush.replace(HBRUSH::default()));
                if !font.is_invalid() { let _ = DeleteObject(font.into()); }
                if !brush.is_invalid() { let _ = DeleteObject(brush.into()); }
                u.items.take();
                if was.is_some() { send(Event::Closed); }
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    })
}

/// Keys, ahead of the edit control.
extern "system" fn field(edit: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    UI.with(|u| unsafe {
        let pass = || DefSubclassProc(edit, msg, wp, lp);
        match msg {
            WM_KEYDOWN | WM_SYSKEYDOWN => if key(u, wp.0 as u16) { LRESULT(0) } else { pass() },
            WM_CHAR | WM_IME_CHAR => {
                let c = wp.0 as u32;
                // Copy, paste, cut, undo and Backspace reach the edit control as characters. The rest would beep.
                if msg == WM_CHAR && (c < 32 && !matches!(c, 3 | 8 | 22 | 24 | 26) || c == 127) { return LRESULT(0); }
                u.adding.set(c >= 32);
                // Half of a pair: say nothing until the other half is in.
                u.half.set((0xD800..0xDC00).contains(&c));
                let r = pass();
                u.adding.set(false);
                r
            }
            // Alt with a letter that nobody took would beep.
            WM_SYSCHAR if wp.0 != 32 => LRESULT(0),
            WM_PASTE => {
                match pasted(edit) { Some(t) => { u.replace(&t); LRESULT(1) } None => LRESULT(0) }
            }
            WM_IME_STARTCOMPOSITION => {
                u.composing.set(true);
                let _ = InvalidateRect(Some(edit), None, true);
                pass()
            }
            WM_IME_ENDCOMPOSITION => {
                u.composing.set(false);
                let _ = InvalidateRect(Some(edit), None, true);
                pass()
            }
            WM_MOUSEWHEEL => { u.wheel((wp.0 >> 16) as i16 as i32); LRESULT(0) }
            WM_PAINT => { let r = pass(); u.draw_hint(); r }
            WM_NCDESTROY => { let _ = RemoveWindowSubclass(edit, Some(field), 1); pass() }
            _ => pass(),
        }
    })
}

/// True when the key is dealt with.
fn key(u: &Ui, vk: u16) -> bool {
    let Some(mode) = u.mode.get() else { return true };
    let k = VIRTUAL_KEY(vk);
    let (ctrl, shift, mut alt) = (down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU));
    // AltGr types characters. It arrives as Ctrl and the right Alt.
    let altgr = ctrl && down(VK_RMENU);
    if altgr { alt = false; }
    let ctrl = ctrl && !altgr;
    let took = |e: Option<Event>| { if let Some(e) = e { send(e) } true };
    if u.composing.get() || vk == VK_PROCESSKEY.0 { return false; }
    if k == VK_RETURN {
        send(Event::Enter { shift, ctrl, alt, index: u.selected.get(), text: u.text() });
        return true;
    }
    if (VK_F1.0..=VK_F24.0).contains(&vk) || alt {
        let offer = !matches!(k, VK_MENU | VK_LMENU | VK_RMENU | VK_CONTROL | VK_SHIFT);
        return offer && UI.with(|u| u.on_key.get())(vk);
    }
    if ctrl {
        match k {
            VK_A if !shift => { u.tail.set(None); u.select(0, u.len()); return true; }
            VK_BACK => { u.erase_word(); return true; }
            VK_C | VK_V | VK_X | VK_Z if !shift => return false,
            VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_INSERT | VK_DELETE | VK_CONTROL | VK_SHIFT => return false,
            _ => return UI.with(|u| u.on_key.get())(vk),
        }
    }
    let page = u.shown.get().max(2) as isize - 1;
    match k {
        VK_ESCAPE => { u.dismiss(true); true }
        VK_UP => took(u.step(-1)),
        VK_DOWN => took(u.step(1)),
        VK_PRIOR => took(u.step(-page.max(2))),
        VK_NEXT => took(u.step(page.max(2))),
        VK_TAB => took(if matches!(mode, Mode::Address | Mode::Switch) { u.step(if shift { -1 } else { 1 }) } else { None }),
        // Takes the completed tail, and says so: the rows may now be others.
        VK_RIGHT | VK_END if !shift && u.tail.get().is_some() => {
            u.tail.set(None);
            u.completable.set(false);
            let end = u.len();
            u.select(end, end);
            took(Some(Event::Changed(u.text())))
        }
        VK_LEFT | VK_HOME => { u.tail.set(None); false }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasting_makes_one_line() {
        assert_eq!(one_line("https://a.com/b\r\n"), "https://a.com/b");
        assert_eq!(one_line("https://a.com/lon\r\n  ger/path\n"), "https://a.com/longer/path");
        assert_eq!(one_line("two\r\nwords"), "two words");
        assert_eq!(one_line("a\tb"), "a b");
        assert_eq!(one_line("https://a.com is\nnice"), "https://a.com is nice");
        assert_eq!(one_line(""), "");
    }
}
