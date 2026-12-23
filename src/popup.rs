//! An extension's own small page, under its icon on the toolbar.
//!
//! Not a tab: a window with one page in it, as large as the page wants to be,
//! gone as soon as anything else is attended to. What it opens becomes a tab.

use crate::app::{later, post, App};
use crate::draw::Palette;
use crate::settings::{b, K};
use crate::web::{self, h, text};
use crate::{address, win};
use std::time::Instant;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("RusearchExtension");
/// In the page's own measure, as Chromium has them.
const LEAST: f64 = 25.0;
const MOST: (f64, f64) = (800.0, 600.0);
/// How wide the page would be left to itself, and how tall it is at the width it has.
const MEASURE: &str = "(()=>{const d=document.documentElement,b=document.body;if(!b)return null;const s=d.style,o=s.width;s.width='max-content';\
    const w=Math.max(d.offsetWidth,b.scrollWidth);s.width=o;return[w,Math.max(d.offsetHeight,b.scrollHeight)]})()";

pub struct Popup {
    /// The browser window it belongs to, and its own.
    pub owner: isize,
    wnd: isize,
    pub ext: String,
    pub opener: u32,
    url: String,
    /// On the screen: its right edge and its top.
    at: (i32, i32),
    ctl: Option<ICoreWebView2Controller>,
    size: (i32, i32),
    shown: bool,
    /// Its page is there, and not the empty one every view starts with.
    ready: bool,
    /// Something else has the keyboard: a dialog of its own, or it is to go.
    left: bool,
    began: Instant,
}

fn hw(h: isize) -> HWND { HWND(h as *mut _) }

impl App {
    pub fn popup_open(&mut self, owner: isize, opener: u32, ext: String, url: String, ubo: bool) {
        // Pressing the icon of the one that is open closes it, and letting go mustn't open it again.
        if self.popup.as_ref().is_some_and(|p| p.ext == ext && p.owner == owner) { return self.popup_close(); }
        if self.popup_gone.take().is_some_and(|(id, at)| id == ext && at.elapsed().as_millis() < 300) { return; }
        self.popup_close();
        self.close_panel();
        crate::menu::close();
        let Some(wnd) = make(owner) else { return };
        trace!("popup: {url}");
        let z = win::dpi(owner) as f64 / 96.0;
        let page = self.view(opener).map(|v| v.url()).filter(|u| !u.is_empty());
        let at = win::ext_anchor(self, owner, &ext);
        self.popup = Some(Popup { owner, wnd, ext, opener, url, at, ctl: None, size: ((LEAST * z) as i32, (LEAST * z) as i32), shown: false, ready: false, left: false, began: Instant::now() });
        let profile = self.profile_of(opener);
        web::controller(hw(wnd), &profile, false, move |a, r| a.popup_attach(wnd, r, page, ubo));
    }
    fn popup_attach(&mut self, wnd: isize, r: std::result::Result<ICoreWebView2Controller, String>, page: Option<String>, ubo: bool) {
        // One that comes after its window is gone has nowhere to be.
        let Some(p) = self.popup.as_mut().filter(|p| p.wnd == wnd) else { if let Ok(c) = r { unsafe { let _ = c.Close(); } } return };
        let Ok(ctl) = r else { return self.popup_close() };
        let origin = format!("chrome-extension://{}/", p.ext);
        let done: Result<()> = (|| unsafe {
            let web = ctl.CoreWebView2()?;
            let st = web.Settings()?;
            // An extension's page is somebody else's: it gets no way to talk to this program.
            st.SetIsWebMessageEnabled(false)?;
            st.SetAreHostObjectsAllowed(false)?;
            st.SetIsStatusBarEnabled(false)?;
            st.SetIsZoomControlEnabled(false)?;
            st.SetAreDevToolsEnabled(b(K::DEVTOOLS))?;
            st.SetAreDefaultContextMenusEnabled(b(K::CTX_MENU))?;
            st.cast::<ICoreWebView2Settings3>()?.SetAreBrowserAcceleratorKeysEnabled(false)?;
            let g = Palette::now().ground;
            ctl.cast::<ICoreWebView2Controller2>()?.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: (g >> 16) as u8, G: (g >> 8) as u8, B: g as u8 })?;
            ctl.SetBounds(RECT { left: 0, top: 0, right: p.size.0, bottom: p.size.1 })?;
            // Its window is out of sight until it has a size, and a page that thinks itself hidden never draws to find one.
            ctl.SetIsVisible(true)?;
            let mut token = 0i64;
            let own = origin.clone();
            web.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |_, a| {
                let Some(a) = a else { return Ok(()) };
                let url = text(|p| a.Uri(p));
                if !url.starts_with(&own) { a.SetCancel(true)?; post(move |a| a.popup_leaves(wnd, url)); }
                Ok(())
            })), &mut token)?;
            web.add_NewWindowRequested(&NewWindowRequestedEventHandler::create(Box::new(move |_, a| {
                let Some(a) = a else { return Ok(()) };
                a.SetHandled(true)?;
                let url = text(|p| a.Uri(p));
                post(move |a| a.popup_leaves(wnd, url));
                Ok(())
            })), &mut token)?;
            web.add_WindowCloseRequested(&WindowCloseRequestedEventHandler::create(Box::new(move |_, _| { post(move |a| a.popup_shut(wnd)); Ok(()) })), &mut token)?;
            web.add_ProcessFailed(&ProcessFailedEventHandler::create(Box::new(move |_, _| { post(move |a| a.popup_shut(wnd)); Ok(()) })), &mut token)?;
            web.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new(move |_, _| { post(move |a| a.popup_ready(wnd)); Ok(()) })), &mut token)?;
            web.cast::<ICoreWebView2_2>()?.add_DOMContentLoaded(&DOMContentLoadedEventHandler::create(Box::new(move |_, _| { post(move |a| a.popup_ready(wnd)); Ok(()) })), &mut token)?;
            let go = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, _| { post(move |a| a.popup_go(wnd)); Ok(()) }));
            web.AddScriptToExecuteOnDocumentCreated(&h(&format!("({})({}, {ubo})", include_str!("../assets/scripts/popup.js").trim(), serde_json::json!(page))), &go)
        })();
        p.ctl = Some(ctl);
        if done.is_err() { self.popup_close() }
    }
    fn popup_web(&self, wnd: isize) -> Option<ICoreWebView2> {
        unsafe { self.popup.as_ref().filter(|p| p.wnd == wnd)?.ctl.as_ref()?.CoreWebView2().ok() }
    }
    fn popup_go(&mut self, wnd: isize) {
        let Some(p) = self.popup.as_ref().filter(|p| p.wnd == wnd) else { return };
        if let Some(web) = self.popup_web(wnd) { unsafe { let _ = web.Navigate(&h(&p.url)); } }
    }
    /// It asked for a page that isn't its own: that one is a tab.
    fn popup_leaves(&mut self, wnd: isize, url: String) {
        let Some(p) = self.popup.as_ref().filter(|p| p.wnd == wnd) else { return };
        let (opener, own) = (p.opener, url.starts_with(&format!("chrome-extension://{}/", p.ext)));
        self.popup_close();
        // Its own pages and the web. Not Rusearch's pages: it is trusted no more than a site is.
        if own || address::is_http(&url) && address::host(&url) != address::host(web::ORIGIN) { self.open_from(opener, &url, true); }
    }
    fn popup_ready(&mut self, wnd: isize) {
        if let Some(p) = self.popup.as_mut().filter(|p| p.wnd == wnd) { p.ready = true; self.popup_measure(wnd) }
    }
    fn popup_measure(&mut self, wnd: isize) {
        let Some(web) = self.popup_web(wnd) else { return };
        let done = ExecuteScriptCompletedHandler::create(Box::new(move |_, json| { post(move |a| a.popup_sized(wnd, &json)); Ok(()) }));
        unsafe { let _ = web.ExecuteScript(&h(MEASURE), &done); }
    }
    fn popup_sized(&mut self, wnd: isize, json: &str) {
        let Some(p) = self.popup.as_mut().filter(|p| p.wnd == wnd) else { return };
        let Ok((w, t)) = serde_json::from_str::<(f64, f64)>(json) else { return };
        let z = win::dpi(p.owner) as f64 / 96.0;
        let size = ((w.clamp(LEAST, MOST.0) * z).round() as i32, (t.clamp(LEAST, MOST.1) * z).round() as i32);
        // Twice the same: it has settled, and can be seen.
        if size == p.size { return self.popup_show(wnd) }
        p.size = size;
        self.popup_place(wnd);
    }
    /// Under its icon, and on the screen that is on.
    fn popup_place(&mut self, wnd: isize) {
        let Some(p) = self.popup.as_ref().filter(|p| p.wnd == wnd) else { return };
        let (w, t) = p.size;
        unsafe {
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromPoint(POINT { x: p.at.0, y: p.at.1 }, MONITOR_DEFAULTTONEAREST), &mut m);
            let k = m.rcWork;
            let (x, y) = ((p.at.0 - w).min(k.right - w).max(k.left), p.at.1.min(k.bottom - t).max(k.top));
            let _ = SetWindowPos(hw(wnd), None, x, y, w, t, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER);
            if !crate::preview::crisp(hw(wnd)) { web::round(hw(wnd), w, t, win::dpi(p.owner) as i32 * 8 / 96) }
            if let Some(c) = &p.ctl { let _ = c.SetBounds(RECT { left: 0, top: 0, right: w, bottom: t }); }
        }
    }
    fn popup_show(&mut self, wnd: isize) {
        let Some(p) = self.popup.as_mut().filter(|p| p.wnd == wnd && !p.shown) else { return };
        p.shown = true;
        if let Some(c) = &p.ctl { unsafe { let _ = c.SetIsVisible(true); let _ = c.NotifyParentWindowPositionChanged(); } }
        self.popup_place(wnd);
        // Showing it gives it the keyboard, which it hands to its page.
        later(move || unsafe { let _ = ShowWindow(hw(wnd), SW_SHOW); let _ = SetForegroundWindow(hw(wnd)); });
    }
    fn popup_tick(&mut self, wnd: isize) {
        let Some(p) = self.popup.as_ref().filter(|p| p.wnd == wnd) else { return };
        if p.left && !holds(wnd) { return self.popup_close(); }
        if !p.ready { return; }
        // A page that never settles, or never answers, is shown as it is.
        if p.began.elapsed().as_millis() > 1000 { self.popup_show(wnd) }
        self.popup_measure(wnd);
    }
    fn popup_focus(&mut self, wnd: isize) {
        if let Some(c) = self.popup.as_ref().filter(|p| p.wnd == wnd).and_then(|p| p.ctl.as_ref()) { unsafe { let _ = c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC); } }
    }
    /// Its window moved or changed size, and its icon with it.
    pub fn popup_shut_for(&mut self, owner: isize) { if self.popup.as_ref().is_some_and(|p| p.owner == owner) { self.popup_close() } }
    /// The keyboard went to a window of another program's, such as Chromium's: that may be a dialog the page asked for.
    fn popup_left(&mut self, wnd: isize, left: bool) { if let Some(p) = self.popup.as_mut().filter(|p| p.wnd == wnd) { p.left = left } }
    fn popup_shut(&mut self, wnd: isize) { if self.popup.as_ref().is_some_and(|p| p.wnd == wnd) { self.popup_close() } }
    /// The window that owns it is in front again once it is gone, and gives the keyboard back to its page.
    pub fn popup_close(&mut self) {
        let Some(p) = self.popup.take() else { return };
        trace!("popup: closes");
        self.popup_gone = Some((p.ext, Instant::now()));
        // Its icon was lit.
        self.repaint(p.owner);
        if let Some(c) = p.ctl { unsafe { let _ = c.Close(); } }
        let wnd = p.wnd;
        later(move || unsafe { let _ = DestroyWindow(hw(wnd)); });
    }
}

/// Whether the window in front is this one or one that belongs to it, such as a file dialog.
fn holds(wnd: isize) -> bool {
    let mut h = unsafe { GetForegroundWindow() };
    while !h.is_invalid() { if h.0 as isize == wnd { return true; } h = unsafe { GetWindow(h, GW_OWNER) }.unwrap_or_default(); }
    false
}

fn make(owner: isize) -> Option<isize> {
    static ONCE: std::sync::Once = std::sync::Once::new();
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        ONCE.call_once(|| { RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), lpszClassName: CLASS, style: CS_DROPSHADOW, ..Default::default() }); });
        let wnd = CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!(""), WS_POPUP | WS_CLIPCHILDREN, 0, 0, 0, 0, Some(hw(owner)), None, Some(inst), None).ok()?;
        SetTimer(Some(wnd), 1, 150, None);
        Some(wnd.0 as isize)
    }
}

unsafe extern "system" fn proc(hwnd: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let wnd = hwnd.0 as isize;
    let zero = LRESULT(0);
    match m {
        WM_ERASEBKGND => {
            // The colour of a blank page while its own is on the way.
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let c = Palette::now().ground;
            let brush = CreateSolidBrush(COLORREF((c & 0xff) << 16 | c & 0xff00 | c >> 16));
            FillRect(HDC(wp.0 as *mut _), &r, brush);
            let _ = DeleteObject(brush.into());
            LRESULT(1)
        }
        WM_TIMER => { post(move |a| a.popup_tick(wnd)); zero }
        WM_SETFOCUS => { post(move |a| a.popup_focus(wnd)); zero }
        WM_ACTIVATE => {
            let left = wp.0 & 0xffff == 0;
            if left && lp.0 != 0 { post(move |a| a.popup_shut(wnd)) } else { post(move |a| a.popup_left(wnd, left)) }
            zero
        }
        // The window behind keeps the look of the one in use.
        WM_NCACTIVATE => { if let Ok(o) = GetWindow(hwnd, GW_OWNER) { SendMessageW(o, WM_NCACTIVATE, Some(WPARAM(usize::from(wp.0 != 0))), None); } LRESULT(1) }
        WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => { post(move |a| a.popup_shut(wnd)); zero }
        WM_CLOSE => { post(move |a| a.popup_shut(wnd)); zero }
        _ => DefWindowProcW(hwnd, m, wp, lp),
    }
}
