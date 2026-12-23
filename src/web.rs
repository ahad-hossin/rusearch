//! Chromium, through WebView2: starting it, making pages, and hearing from them.
//!
//! Handlers never touch the app directly. What must be answered on the spot is
//! answered from settings; everything else is posted to the queue.

use crate::app::{self, post, App};
use crate::settings::{b, i, is, l, s, K};
use crate::{address, keys, pages, shield};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{CoreWebView2EnvironmentOptions, *};
use windows::core::{w, Interface, Result, BOOL, HSTRING, PWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, CreateSolidBrush, DeleteObject, FillRect, SetWindowRgn, HDC};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::System::Com::IStream;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_SHIFT};
use windows::Win32::UI::Shell::SHCreateMemStream;

/// Where our own pages are. A scheme of our own, because an extension let into every site is let into any https address.
const ORIGIN: &str = "rusearch://app/";
/// An engine before 110 has no such schemes, and one might refuse ours: then the pages are where they were, and as open to extensions.
pub fn origin() -> &'static str { if OLD.get() { address::WAS } else { ORIGIN } }
/// What follows the origin in an address of ours.
pub fn own(url: &str) -> Option<&str> { url.strip_prefix(origin()) }
/// search://name as Chromium knows it.
pub fn real(url: &str) -> String {
    match url.strip_prefix("search://").or_else(|| url.strip_prefix(ORIGIN)) { Some(n) => format!("{}{}", origin(), n.trim_end_matches('/')), None => url.to_string() }
}

pub struct View {
    pub ctl: ICoreWebView2Controller,
    pub web: ICoreWebView2,
    host: HWND,
    tab: u32,
    at: Cell<(RECT, i32)>,
    pub shown: bool,
    pub frozen: bool,
    /// Blocks through our own process: private tabs, or extensions switched off.
    /// This program itself blocks for this page, request by request: no extension does.
    pub soft: bool,
    /// No extension runs here: a private page, or they are off altogether.
    pub bare: bool,
    filtered: bool,
    pub scripts: Vec<String>,
    /// Counts the times they were cleared: one still on its way in then is out of date.
    round: u32,
    /// Scripts Chromium hasn't confirmed yet. A page started before that may come without them.
    pub coming: Cell<u32>,
    pub begun: bool,
    /// Where this program last sent it, up to any #.
    want: Rc<RefCell<String>>,
}

pub type NewWindow = (ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2Deferral);

thread_local! {
    static ENV: RefCell<Option<ICoreWebView2Environment>> = const { RefCell::new(None) };
    /// The tab whose Settings page is listening for a new shortcut.
    pub static RECORDING: Cell<u32> = const { Cell::new(0) };
    static STARTING: Cell<bool> = const { Cell::new(false) };
    static OLD: Cell<bool> = const { Cell::new(false) };
    pub static BLOCKER: RefCell<Rc<shield::Blocker>> = RefCell::new(Rc::new(shield::Blocker::default()));
    /// Hosts that answered http only, for this run.
    pub static PLAIN: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

pub fn h(text: &str) -> HSTRING { HSTRING::from(text) }

/// Reads a string out-parameter.
pub fn text(f: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut p = PWSTR::null();
    if f(&mut p).is_err() { return String::new(); }
    take_pwstr(p)
}
pub fn flag(f: impl FnOnce(*mut BOOL) -> Result<()>) -> bool {
    let mut v = BOOL(0);
    f(&mut v).is_ok() && v.as_bool()
}

pub fn env() -> Option<ICoreWebView2Environment> { ENV.with_borrow(|e| e.clone()) }

pub fn version() -> String {
    env().map(|e| text(|p| unsafe { e.BrowserVersionString(p) })).unwrap_or_default()
}

/// The command line Chromium starts with, from the settings.
pub fn arguments() -> String {
    let mut args: Vec<String> = vec!["--no-first-run".into()];
    let mut on: Vec<String> = l(K::FEATURES_ON).to_vec();
    let mut js: Vec<String> = vec![];
    let mut off: Vec<String> = l(K::FEATURES_OFF).to_vec();
    if b(K::NO_SPARE) { off.push("SpareRendererForSitePerProcess".into()); }
    if b(K::NO_PRERENDER) { off.push("Prerender2".into()); }
    if b(K::LITE) { args.push("--enable-low-end-device-mode".into()); js.push("--gc-memory-reducer-start-delay-ms=1000".into()); }
    if b(K::PER_SITE) { args.push("--process-per-site".into()); }
    if i(K::RENDERERS) > 0 { args.push(format!("--renderer-process-limit={}", i(K::RENDERERS))); }
    // Lean mode on its own would stop a page at about 260 MB of JavaScript, and heavy ones die there.
    if b(K::LITE) && i(K::JS_HEAP) == 0 { js.push("--max-old-space-size=4096".into()); }
    if i(K::JS_HEAP) > 0 { js.push(format!("--max-old-space-size={}", i(K::JS_HEAP).max(128))); }
    if i(K::DISK_CACHE) > 0 { args.push(format!("--disk-cache-size={}", i(K::DISK_CACHE) * 1024 * 1024)); }
    if is(K::AUTOPLAY, "gesture") { args.push("--autoplay-policy=user-gesture-required".into()); }
    if !b(K::SMOOTH) { args.push("--disable-smooth-scrolling".into()); }
    if !b(K::GPU) { args.push("--disable-gpu".into()); }
    if b(K::WEBRTC) { args.push("--force-webrtc-ip-handling-policy=default_public_interface_only".into()); }
    if !s(K::PROXY).is_empty() { args.push(format!("--proxy-server=\"{}\"", s(K::PROXY).replace('"', ""))); }
    for a in crate::ubo::arguments().iter().chain(l(K::ARGS).iter()) {
        // Chromium keeps only the last of these, so ours and yours are joined.
        if let Some(f) = a.strip_prefix("--enable-features=") { on.extend(f.split(',').map(str::to_string)) }
        else if let Some(f) = a.strip_prefix("--disable-features=") { off.extend(f.split(',').map(str::to_string)) }
        else if let Some(f) = a.strip_prefix("--js-flags=") { js.push(f.trim_matches('"').to_string()) }
        else { args.push(a.clone()) }
    }
    if !on.is_empty() { args.push(format!("--enable-features={}", on.join(","))); }
    if !off.is_empty() { args.push(format!("--disable-features={}", off.join(","))); }
    if !js.is_empty() { args.push(format!("--js-flags=\"{}\"", js.join(" "))); }
    args.join(" ")
}

/// Starts Chromium. Pages asked for meanwhile are made once it is up.
pub fn start(data: &std::path::Path) {
    if STARTING.replace(true) || env().is_some() { return; }
    let o = CoreWebView2EnvironmentOptions::default();
    unsafe {
        o.set_additional_browser_arguments(arguments());
        o.set_language(s(K::LANG).to_string());
        o.set_are_browser_extensions_enabled(b(K::EXTENSIONS));
        o.set_enable_tracking_prevention(!is(K::TRACKING, "none"));
        o.set_target_compatible_browser_version("100.0.1185.0".into());
        if !OLD.get() {
            let own = CoreWebView2CustomSchemeRegistration::new("rusearch".into());
            own.set_treat_as_secure(true);
            own.set_has_authority_component(true);
            own.set_allowed_origins(vec![ORIGIN.trim_end_matches('/').into()]);
            o.set_scheme_registrations(vec![Some(own.into())]);
        }
        if is(K::SCROLLBAR, "overlay") { o.set_scroll_bar_style(COREWEBVIEW2_SCROLLBAR_STYLE_FLUENT_OVERLAY); }
        let channel = match &*s(K::CHANNEL) {
            "beta" => COREWEBVIEW2_RELEASE_CHANNELS_BETA,
            "dev" => COREWEBVIEW2_RELEASE_CHANNELS_DEV,
            "canary" => COREWEBVIEW2_RELEASE_CHANNELS_CANARY,
            _ => COREWEBVIEW2_RELEASE_CHANNELS_STABLE,
        };
        // Stable stays as the way out when the chosen channel isn't installed.
        o.set_release_channels(channel | COREWEBVIEW2_RELEASE_CHANNELS_STABLE);
        if channel != COREWEBVIEW2_RELEASE_CHANNELS_STABLE { o.set_channel_search_kind(COREWEBVIEW2_CHANNEL_SEARCH_KIND_LEAST_STABLE); }
        let o: ICoreWebView2EnvironmentOptions = o.into();
        let folder = s(K::RUNTIME);
        let folder = if folder.is_empty() { HSTRING::new() } else { h(&folder) };
        trace!("asks for Chromium");
        // Once more without the scheme, in case that is what it wouldn't take.
        fn failed(data: std::path::PathBuf, why: String) {
            if OLD.replace(!OLD.get()) { post(move |a| a.engine_failed(why)) } else { app::later(move || start(&data)) }
        }
        let folder_of = data.to_path_buf();
        let r = CreateCoreWebView2EnvironmentWithOptions(&folder, &h(&data.to_string_lossy()), &o,
            &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|r, env| {
                trace!("has Chromium: {r:?}");
                STARTING.set(false);
                match (r, env) {
                    (Ok(()), Some(env)) => {
                        ENV.set(Some(env));
                        if crate::blocker::major() < 110 { OLD.set(true) }
                        post(App::engine_up);
                    }
                    (r, _) => failed(folder_of, r.err().map(|e| e.to_string()).unwrap_or_default()),
                }
                Ok(())
            })));
        if let Err(e) = r {
            STARTING.set(false);
            failed(data.to_path_buf(), e.to_string());
        }
    }
}

pub fn drop_env() { ENV.set(None); }

/// Asks for a page. `App::attach` gets it when it is ready.
/// The window each page lives in: ours, so that it can have round corners and be moved without the page noticing.
fn host(parent: HWND) -> HWND {
    static ONCE: std::sync::Once = std::sync::Once::new();
    unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if m == WM_ERASEBKGND {
            // The colour of a blank page, not a flash of white.
            let mut r = RECT::default();
            let _ = GetClientRect(h, &mut r);
            let c = crate::draw::Palette::now().ground;
            let brush = CreateSolidBrush(COLORREF((c & 0xff) << 16 | c & 0xff00 | c >> 16));
            FillRect(HDC(wp.0 as *mut _), &r, brush);
            let _ = DeleteObject(brush.into());
            return LRESULT(1);
        }
        DefWindowProcW(h, m, wp, lp)
    }
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        ONCE.call_once(|| { RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("RusearchPage"), ..Default::default() }); });
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("RusearchPage"), w!(""), WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN, 0, 0, 0, 0, Some(parent), None, Some(inst), None).unwrap_or_default()
    }
}
/// Cuts a window's corners. Windows keeps the region.
pub fn round(h: HWND, w: i32, hh: i32, radius: i32) {
    unsafe { let _ = SetWindowRgn(h, if radius > 0 { Some(CreateRoundRectRgn(0, 0, w + 1, hh + 1, radius * 2, radius * 2)) } else { None }, true); }
}

pub fn create(tab: u32, parent: HWND, profile: &str, private: bool) {
    if env().is_none() { return; }
    let at = host(parent).0 as isize;
    trace!("tab {tab}: asks for a page");
    controller(HWND(at as *mut _), profile, private, move |a, r| {
        trace!("tab {tab}: has a page: {}", r.is_ok());
        match r {
            Ok(ctl) => a.attach(tab, ctl, HWND(at as *mut _)),
            Err(e) => { drop_host(at); a.view_failed(tab, e) }
        }
    });
}
/// A page of Chromium's in a window of ours. `then` gets it, or why there is none.
pub fn controller(hwnd: HWND, profile: &str, private: bool, then: impl FnOnce(&mut App, std::result::Result<ICoreWebView2Controller, String>) + 'static) {
    let Some(env) = env() else { return };
    let then = Rc::new(Cell::new(Some(then)));
    let late = then.clone();
    let done = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |r, ctl| {
        let r = ctl.ok_or_else(|| r.err().map(|e| e.to_string()).unwrap_or_default());
        if let Some(f) = late.take() { post(move |a| f(a, r)) }
        Ok(())
    }));
    let r = unsafe {
        match env.cast::<ICoreWebView2Environment10>() {
            Ok(e10) => e10.CreateCoreWebView2ControllerOptions().and_then(|o| {
                if !profile.is_empty() { o.SetProfileName(&h(profile))?; }
                o.SetIsInPrivateModeEnabled(private)?;
                e10.CreateCoreWebView2ControllerWithOptions(hwnd, &o, &done)
            }),
            // Without profiles there is no private mode either: refuse rather than pretend.
            Err(e) if private || !profile.is_empty() => Err(e),
            Err(_) => env.CreateCoreWebView2Controller(hwnd, &done),
        }
    };
    if let Err(e) = r { if let Some(f) = then.take() { post(move |a| f(a, Err(e.to_string()))) } }
}

fn drop_host(h: isize) { app::later(move || unsafe { let _ = DestroyWindow(HWND(h as *mut _)); }) }

fn mods() -> (bool, bool, bool) {
    unsafe { (GetKeyState(VK_CONTROL.0 as i32) < 0, GetKeyState(VK_SHIFT.0 as i32) < 0, GetKeyState(VK_MENU.0 as i32) < 0) }
}

/// The key just pressed, if it runs a command. Ctrl+1…9 go to a tab.
pub fn key_action(vk: u16) -> Option<Box<dyn FnOnce(&mut App)>> {
    let (ctrl, shift, alt) = mods();
    if let Some(cmd) = keys::command_for(keys::Combo { vk, ctrl, shift, alt }) {
        return Some(Box::new(move |a| a.run(cmd)));
    }
    if ctrl && !shift && !alt && (0x31..=0x39).contains(&vk) { return Some(Box::new(move |a| a.jump((vk - 0x31) as usize))); }
    None
}

impl View {
    pub fn new(tab: u32, ctl: ICoreWebView2Controller, host: HWND, private: bool) -> Result<View> {
        let web = unsafe { ctl.CoreWebView2()? };
        let mut v = View { ctl, web, host, tab, at: Cell::new((RECT::default(), 0)), shown: false, frozen: false, soft: private || !b(K::EXTENSIONS), bare: private || !b(K::EXTENSIONS), scripts: vec![], round: 0, coming: Cell::new(0), begun: false, filtered: false, want: Rc::default() };
        v.apply();
        v.listen(tab, private)?;
        Ok(v)
    }

    pub fn profile(&self) -> Option<ICoreWebView2Profile> {
        unsafe { self.web.cast::<ICoreWebView2_13>().ok()?.Profile().ok() }
    }

    /// Everything the settings say about a page that can change while it is open.
    pub fn apply(&self) {
        unsafe {
            let _: Result<()> = (|| {
                let st = self.web.Settings()?;
                st.SetIsScriptEnabled(b(K::JS) || own(&self.url()).is_some())?;
                st.SetIsStatusBarEnabled(b(K::STATUS))?;
                st.SetAreDevToolsEnabled(b(K::DEVTOOLS))?;
                st.SetAreDefaultContextMenusEnabled(b(K::CTX_MENU))?;
                st.SetIsZoomControlEnabled(b(K::WHEEL_ZOOM))?;
                st.SetIsBuiltInErrorPageEnabled(b(K::ERROR_PAGE))?;
                st.SetAreHostObjectsAllowed(false)?;
                let ua = s(K::USER_AGENT);
                if !ua.is_empty() { st.cast::<ICoreWebView2Settings2>()?.SetUserAgent(&h(&ua))?; }
                st.cast::<ICoreWebView2Settings3>()?.SetAreBrowserAcceleratorKeysEnabled(false)?;
                let s4 = st.cast::<ICoreWebView2Settings4>()?;
                s4.SetIsPasswordAutosaveEnabled(b(K::PASSWORDS))?;
                s4.SetIsGeneralAutofillEnabled(b(K::AUTOFILL))?;
                st.cast::<ICoreWebView2Settings5>()?.SetIsPinchZoomEnabled(b(K::PINCH))?;
                st.cast::<ICoreWebView2Settings6>()?.SetIsSwipeNavigationEnabled(b(K::SWIPE))?;
                st.cast::<ICoreWebView2Settings8>()?.SetIsReputationCheckingRequired(b(K::SMARTSCREEN))
            })();
            if let Some(p) = self.profile() {
                let _ = p.SetPreferredColorScheme(match &*s(K::THEME) {
                    "light" => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
                    "dark" => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
                    _ => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO,
                });
                if !s(K::DL_FOLDER).is_empty() { let _ = p.SetDefaultDownloadFolderPath(&h(&s(K::DL_FOLDER))); }
                if let Ok(p) = p.cast::<ICoreWebView2Profile3>() {
                    let _ = p.SetPreferredTrackingPreventionLevel(match &*s(K::TRACKING) {
                        "none" => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE,
                        "basic" => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BASIC,
                        "strict" => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT,
                        _ => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED,
                    });
                }
            }
            if let Ok(c) = self.ctl.cast::<ICoreWebView2Controller2>() {
                let g = crate::draw::Palette::now().ground;
                let _ = c.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: (g >> 16) as u8, G: (g >> 8) as u8, B: g as u8 });
            }
        }
    }

    fn listen(&mut self, tab: u32, private: bool) -> Result<()> {
        let (web, ctl) = (&self.web, &self.ctl);
        let mut token = 0i64;
        macro_rules! on {
            ($on:expr, $add:ident, $handler:ident, $f:expr) => { $on.$add(&$handler::create(Box::new($f)), &mut token)? };
        }
        unsafe {
            let want = self.want.clone();
            on!(web, add_NavigationStarting, NavigationStartingEventHandler, move |w, a| {
                let Some(a) = a else { return Ok(()) };
                let url = text(|p| a.Uri(p));
                // Our pages are gone to by this program, from one another and by going back: never because a page or an extension says so.
                let asked = want.take();
                if own(&url).is_some() && asked != url.split('#').next().unwrap_or("") && !w.is_some_and(|w| own(&text(|p| w.Source(p))).is_some()) {
                    let mut kind = COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT;
                    if let Ok(a) = a.cast::<ICoreWebView2NavigationStartingEventArgs3>() { a.NavigationKind(&mut kind)?; }
                    if kind != COREWEBVIEW2_NAVIGATION_KIND_BACK_OR_FORWARD { return a.SetCancel(true); }
                }
                let redirected = flag(|p| a.IsRedirected(p));
                let posting = a.RequestHeaders().map(|r| flag(|p| r.Contains(&h("Content-Type"), p))).unwrap_or(false);
                if !redirected && !posting {
                    if b(K::HTTPS) {
                        if let Some(up) = address::https_upgrade(&url) {
                            if !PLAIN.with_borrow(|p| address::host(&url).is_some_and(|x| p.contains(x))) {
                                a.SetCancel(true)?;
                                post(move |app| app.upgraded(tab, url, up));
                                return Ok(());
                            }
                        }
                    }
                    if private && b(K::CLICK_IDS) {
                        let clean = address::clean(&url);
                        if clean != url {
                            a.SetCancel(true)?;
                            post(move |app| app.go(tab, &clean));
                            return Ok(());
                        }
                    }
                }
                let mut id = 0;
                a.NavigationId(&mut id)?;
                trace!("tab {tab}: begins to load");
                post(move |app| app.nav_started(tab, id, url));
                Ok(())
            });
            on!(web, add_ContentLoading, ContentLoadingEventHandler, move |_, _| { post(move |a| a.nav_step(tab, 60)); Ok(()) });
            if let Ok(w2) = web.cast::<ICoreWebView2_2>() {
                on!(w2, add_DOMContentLoaded, DOMContentLoadedEventHandler, move |_, _| { post(move |a| a.nav_step(tab, 85)); Ok(()) });
            }
            on!(web, add_NavigationCompleted, NavigationCompletedEventHandler, move |_, a| {
                let Some(a) = a else { return Ok(()) };
                let ok = flag(|p| a.IsSuccess(p));
                trace!("tab {tab}: loaded {ok}");
                let mut why = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                let _ = a.WebErrorStatus(&mut why);
                let mut id = 0;
                a.NavigationId(&mut id)?;
                post(move |app| app.nav_done(tab, id, ok, why));
                Ok(())
            });
            on!(web, add_SourceChanged, SourceChangedEventHandler, move |w, a| {
                let Some(w) = w else { return Ok(()) };
                let url = text(|p| w.Source(p));
                let same_page = a.is_some_and(|a| !flag(|p| a.IsNewDocument(p)));
                post(move |app| app.source(tab, url, same_page));
                Ok(())
            });
            on!(web, add_DocumentTitleChanged, DocumentTitleChangedEventHandler, move |w, _| {
                let Some(w) = w else { return Ok(()) };
                let t = text(|p| w.DocumentTitle(p));
                post(move |app| app.titled(tab, t));
                Ok(())
            });
            on!(web, add_HistoryChanged, HistoryChangedEventHandler, move |_, _| { post(move |a| a.touch_bar(tab)); Ok(()) });
            on!(web, add_NewWindowRequested, NewWindowRequestedEventHandler, move |w, a| {
                let Some(a) = a else { return Ok(()) };
                if b(K::POPUPS_BLOCK) && !flag(|p| a.IsUserInitiated(p)) { return a.SetHandled(true); }
                let url = text(|p| a.Uri(p));
                // Not even for a page of ours: a tab an extension makes comes by here as if the page in front had asked, and you had clicked.
                if own(&url).is_some() { return a.SetHandled(true); }
                if let (Some(w), Some(to)) = (w, address::host(&url)) {
                    let page = text(|p| w.Source(p));
                    if address::host(&page).is_some_and(|from| BLOCKER.with_borrow(|x| x.popup(to, from))) { return a.SetHandled(true); }
                }
                let mut size = None;
                if let Ok(f) = a.WindowFeatures() {
                    if flag(|p| f.HasSize(p)) {
                        let (mut w, mut hh) = (0, 0);
                        f.Width(&mut w)?;
                        f.Height(&mut hh)?;
                        size = Some((w, hh));
                    }
                }
                let (ctrl, shift, _) = mods();
                let d = a.GetDeferral()?;
                post(move |app| app.new_window(tab, url, size, ctrl && !shift, (a, d)));
                Ok(())
            });
            on!(web, add_WindowCloseRequested, WindowCloseRequestedEventHandler, move |_, _| { post(move |a| a.close_tab(tab)); Ok(()) });
            on!(web, add_ProcessFailed, ProcessFailedEventHandler, move |_, a| {
                let Some(a) = a else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                a.ProcessFailedKind(&mut kind)?;
                post(move |app| match kind {
                    COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => app.engine_lost(),
                    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => app.crashed(tab),
                    _ => {}
                });
                Ok(())
            });
            on!(web, add_ContainsFullScreenElementChanged, ContainsFullScreenElementChangedEventHandler, move |w, _| {
                let full = w.is_some_and(|w| flag(|p| w.ContainsFullScreenElement(p)));
                post(move |a| a.page_full(tab, full));
                Ok(())
            });
            on!(web, add_PermissionRequested, PermissionRequestedEventHandler, move |_, a| {
                let Some(a) = a else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                a.PermissionKind(&mut kind)?;
                let k = match kind {
                    COREWEBVIEW2_PERMISSION_KIND_CAMERA => K::P_CAMERA,
                    COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => K::P_MIC,
                    COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => K::P_LOCATION,
                    COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => K::P_NOTIFY,
                    COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => K::P_CLIPBOARD,
                    COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS => K::P_SENSORS,
                    COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE => K::P_FILES,
                    COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS => K::P_DOWNLOADS,
                    COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS => K::P_FONTS,
                    COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES => K::P_MIDI,
                    COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT => K::P_WINDOWS,
                    _ => return Ok(()),
                };
                let state = match &*s(k) {
                    "allow" => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                    "block" => COREWEBVIEW2_PERMISSION_STATE_DENY,
                    _ => return Ok(()),
                };
                a.SetState(state)?;
                // The answer lives in our settings: kept by Chromium too, changing the setting would do nothing.
                if let Ok(a) = a.cast::<ICoreWebView2PermissionRequestedEventArgs3>() { a.SetSavesInProfile(false)?; }
                Ok(())
            });
            on!(web, add_WebMessageReceived, WebMessageReceivedEventHandler, move |w, a| {
                let Some(a) = a else { return Ok(()) };
                let ours = own(&text(|p| a.Source(p))).is_some();
                let json = text(|p| a.WebMessageAsJson(p));
                if json.len() > 8 << 20 { return Ok(()); }
                if !ours && json.starts_with("{\"shield\"") {
                    let page = text(|p| a.Source(p));
                    let (Some(w), Some(host)) = (w, address::host(&page)) else { return Ok(()) };
                    let (say, run) = BLOCKER.with_borrow(|x| x.answer(host, &json));
                    if let Some(say) = say { w.PostWebMessageAsJson(&h(&say))?; }
                    // Runs where the page's own rules about scripts don't reach.
                    if let Some(run) = run { w.ExecuteScript(&h(&run), None::<&ICoreWebView2ExecuteScriptCompletedHandler>)?; }
                    return Ok(());
                }
                if ours { app::later(move || pages::message(tab, &json)); } else { post(move |a| a.picker_said(tab, &json)); }
                Ok(())
            });
            web.AddWebResourceRequestedFilter(&h(&format!("{}*", origin())), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            on!(web, add_WebResourceRequested, WebResourceRequestedEventHandler, move |w, a| {
                let (Some(w), Some(a), Some(env)) = (w, a, env()) else { return Ok(()) };
                let r = a.Request()?;
                let url = text(|p| r.Uri(p));
                if let Some(path) = own(&url) {
                    let mut kind = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
                    a.ResourceContext(&mut kind)?;
                    // A page that isn't ours gets no part of one, and no answer. The pages themselves are kept from it where they start.
                    if kind != COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT && own(&text(|p| w.Source(p))).is_none() { return Ok(()); }
                    let path = path.split(['?', '#']).next().unwrap_or("");
                    let (code, kind, body) = pages::file(path);
                    let head = format!("Content-Type: {kind}\r\nCache-Control: no-store\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
                        Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data: https:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'");
                    let body = SHCreateMemStream(Some(body));
                    let answer = env.CreateWebResourceResponse(body.as_ref(), code, &h(if code == 200 { "OK" } else { "Not Found" }), &h(&head))?;
                    return a.SetResponse(&answer);
                }
                if !b(K::SHIELD) { return Ok(()); }
                let page = text(|p| w.Source(p));
                let (Some(to), Some(from)) = (address::host(&url), address::host(&page)) else { return Ok(()) };
                if BLOCKER.with_borrow(|x| x.blocks(to, from)) {
                    let answer = env.CreateWebResourceResponse(None::<&IStream>, 403, &h("Blocked"), &h(""))?;
                    a.SetResponse(&answer)?;
                }
                Ok(())
            });
            if let Ok(w4) = web.cast::<ICoreWebView2_4>() {
                on!(w4, add_DownloadStarting, DownloadStartingEventHandler, move |_, a| {
                    let Some(a) = a else { return Ok(()) };
                    if !b(K::DL_BUBBLE) { a.SetHandled(true)?; }
                    crate::downloads::aim(&a);
                    let op = a.DownloadOperation()?;
                    if b(K::DL_ASK) {
                        let d = a.GetDeferral()?;
                        app::later(move || crate::downloads::ask(tab, a, d, op));
                    } else {
                        post(move |app| app.download_started(tab, op));
                    }
                    Ok(())
                });
            }
            if let Ok(w8) = web.cast::<ICoreWebView2_8>() {
                on!(w8, add_IsDocumentPlayingAudioChanged, IsDocumentPlayingAudioChangedEventHandler, move |w, _| {
                    let on = w.and_then(|w| w.cast::<ICoreWebView2_8>().ok()).is_some_and(|w| flag(|p| w.IsDocumentPlayingAudio(p)));
                    post(move |a| a.sounding(tab, on));
                    Ok(())
                });
            }
            if let Ok(w15) = web.cast::<ICoreWebView2_15>() {
                on!(w15, add_FaviconChanged, FaviconChangedEventHandler, move |w, _| {
                    let Some(w) = w.and_then(|w| w.cast::<ICoreWebView2_15>().ok()) else { return Ok(()) };
                    w.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &GetFaviconCompletedHandler::create(Box::new(move |r, st| {
                        if let (Ok(()), Some(st)) = (r, st) {
                            let png = read_all(&st, 1 << 20);
                            post(move |a| a.favicon(tab, png));
                        }
                        Ok(())
                    })))
                });
            }
            if let Ok(w11) = web.cast::<ICoreWebView2_11>() {
                on!(w11, add_ContextMenuRequested, ContextMenuRequestedEventHandler, move |_, a| {
                    if let Some(a) = a { menu(tab, &a)?; }
                    Ok(())
                });
            }
            on!(ctl, add_AcceleratorKeyPressed, AcceleratorKeyPressedEventHandler, move |_, a| {
                let Some(a) = a else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                a.KeyEventKind(&mut kind)?;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN { return Ok(()); }
                let mut vk = 0;
                a.VirtualKey(&mut vk)?;
                if vk == VK_ESCAPE.0 as u32 { post(move |app| app.escape(tab)); return Ok(()); }
                if RECORDING.get() == tab { return Ok(()); }
                if let Some(f) = key_action(vk as u16) {
                    a.SetHandled(true)?;
                    app::push(app::Job::App(f));
                }
                Ok(())
            });
            on!(ctl, add_GotFocus, FocusChangedEventHandler, move |_, _| { post(move |a| a.focused(tab)); Ok(()) });
            on!(ctl, add_ZoomFactorChanged, ZoomFactorChangedEventHandler, move |c, _| {
                let mut z = 1.0;
                if let Some(c) = c { c.ZoomFactor(&mut z)?; }
                post(move |a| a.zoomed(tab, z));
                Ok(())
            });
        }
        Ok(())
    }

    pub fn url(&self) -> String { text(|p| unsafe { self.web.Source(p) }) }
    pub fn go(&self, url: &str) -> bool { self.want.replace(url.split('#').next().unwrap_or("").into()); unsafe { self.web.Navigate(&h(url)).is_ok() } }
    pub fn can(&self, back: bool) -> bool { flag(|p| unsafe { if back { self.web.CanGoBack(p) } else { self.web.CanGoForward(p) } }) }

    pub fn script(&self, js: &str) {
        unsafe { let _ = self.web.ExecuteScript(&h(js), None::<&ICoreWebView2ExecuteScriptCompletedHandler>); }
    }
    /// Runs a script and hands its JSON result to the app.
    pub fn ask(&self, js: &str, then: impl FnOnce(&mut App, String) + 'static) {
        let done = ExecuteScriptCompletedHandler::create(Box::new(move |_, json| { post(move |a| then(a, json)); Ok(()) }));
        unsafe { let _ = self.web.ExecuteScript(&h(js), &done); }
    }
    pub fn cdp(&self, method: &str, params: &str, then: impl FnOnce(&mut App, String) + 'static) {
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, json| { post(move |a| then(a, json)); Ok(()) }));
        unsafe { let _ = self.web.CallDevToolsProtocolMethod(&h(method), &h(params), &done); }
    }
    /// Asks to see every request, where that is how ads are kept out.
    pub fn filter(&mut self) {
        if !self.soft || self.filtered || !b(K::SHIELD) { return; }
        self.filtered = unsafe { self.web.AddWebResourceRequestedFilter(&h("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL) }.is_ok();
    }
    pub fn send(&self, json: &str) { unsafe { let _ = self.web.PostWebMessageAsJson(&h(json)); } }

    /// Runs on every document from the next one on. `then` hears when it is in place.
    pub fn at_start(&self, tab: u32, js: &str) {
        let round = self.round;
        let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, id| {
            post(move |a| if let Some(v) = a.view_mut(tab) { if v.round == round { v.scripts.push(id) } else { v.drop_script(&id) } });
            post(move |a| a.script_in(tab));
            Ok(())
        }));
        if unsafe { self.web.AddScriptToExecuteOnDocumentCreated(&h(js), &done) }.is_ok() { self.coming.set(self.coming.get() + 1) }
    }
    pub fn clear_scripts(&mut self) {
        self.round += 1;
        for id in std::mem::take(&mut self.scripts) { self.drop_script(&id) }
    }
    fn drop_script(&self, id: &str) { unsafe { let _ = self.web.RemoveScriptToExecuteOnDocumentCreated(&h(id)); } }

    pub fn place(&self, r: RECT, radius: i32) {
        let (was, had) = self.at.replace((r, radius));
        if (was, had) == (r, radius) { return; }
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let same = (was.right - was.left, was.bottom - was.top) == (w, h);
        unsafe {
            let _ = SetWindowPos(self.host, None, r.left, r.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE | if same { SET_WINDOW_POS_FLAGS(0) } else { SWP_NOCOPYBITS });
            if !same || had != radius { round(self.host, w, h, radius) }
            if same { let _ = self.ctl.NotifyParentWindowPositionChanged(); } else { let _ = self.ctl.SetBounds(RECT { left: 0, top: 0, right: w, bottom: h }); }
        }
    }
    /// To another window, page and all.
    pub fn move_to(&self, parent: HWND) {
        unsafe { let _ = SetParent(self.host, Some(parent)); let _ = self.ctl.NotifyParentWindowPositionChanged(); }
        self.at.set((RECT::default(), -1));
    }
    pub fn show(&mut self, on: bool) {
        if self.shown == on { return; }
        self.shown = on;
        unsafe {
            if on { self.thaw() }
            let _ = self.ctl.SetIsVisible(on);
            let _ = ShowWindow(self.host, if on { SW_SHOWNA } else { SW_HIDE });
        }
    }
    /// Stops the page where it is. All of it stays in memory; Chromium refuses if the page is at something.
    pub fn freeze(&mut self) {
        if self.frozen || self.shown { return; }
        let tab = self.tab;
        let Ok(w) = self.web.cast::<ICoreWebView2_3>() else { return };
        let done = TrySuspendCompletedHandler::create(Box::new(move |r, ok| {
            if r.is_err() || !ok { post(move |a| if let Some(v) = a.view_mut(tab) { v.frozen = false }) }
            Ok(())
        }));
        self.frozen = unsafe { w.TrySuspend(&done) }.is_ok();
    }
    pub fn thaw(&mut self) {
        if std::mem::take(&mut self.frozen) { if let Ok(w) = self.web.cast::<ICoreWebView2_3>() { unsafe { let _ = w.Resume(); } } }
        // Pausing lowers this by itself, and a pause that was refused doesn't put it back.
        self.level(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
    }
    /// Still running, without its caches.
    pub fn slim(&self) { self.level(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW) }
    fn level(&self, to: COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL) {
        let Ok(w) = self.web.cast::<ICoreWebView2_19>() else { return };
        let mut now = COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL::default();
        unsafe { if w.MemoryUsageTargetLevel(&mut now).is_ok() && now != to { let _ = w.SetMemoryUsageTargetLevel(to); } }
    }
    pub fn mute(&self, on: bool) {
        if let Ok(w) = self.web.cast::<ICoreWebView2_8>() { unsafe { let _ = w.SetIsMuted(on); } }
    }
    pub fn focus(&self) { unsafe { let _ = self.ctl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC); } }
    pub fn close(self) { unsafe { let _ = self.ctl.Close(); } drop_host(self.host.0 as isize) }
}

pub fn read_all(st: &IStream, most: usize) -> Vec<u8> {
    let mut out = vec![];
    let mut buf = [0u8; 8192];
    while out.len() < most {
        let mut n = 0u32;
        let r = unsafe { st.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut n)) };
        if r.is_err() || n == 0 { break; }
        out.extend_from_slice(&buf[..n as usize]);
    }
    out
}

/// Our own rows in Chromium's right-click menu.
fn menu(tab: u32, a: &ICoreWebView2ContextMenuRequestedEventArgs) -> Result<()> {
    unsafe {
        let Some(env) = env().and_then(|e| e.cast::<ICoreWebView2Environment9>().ok()) else { return Ok(()) };
        let items = a.MenuItems()?;
        let t = a.ContextMenuTarget()?;
        let mut at = 0;
        let mut add = |label: &str, f: Box<dyn Fn(&mut App)>| -> Result<()> {
            let item = env.CreateContextMenuItem(&h(label), None::<&IStream>, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND)?;
            let mut token = 0;
            let f = Rc::new(f);
            item.add_CustomItemSelected(&CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                let f = f.clone();
                post(move |a| f(a));
                Ok(())
            })), &mut token)?;
            items.InsertValueAtIndex(at, &item)?;
            at += 1;
            Ok(())
        };
        // A link to a page of ours, on a page that isn't, opens nothing.
        if flag(|p| t.HasLinkUri(p)) && (own(&text(|p| t.LinkUri(p))).is_none() || own(&text(|p| t.PageUri(p))).is_some()) {
            let url = text(|p| t.LinkUri(p));
            let (u1, u2, u3, u4) = (url.clone(), url.clone(), url.clone(), url);
            let mut at = POINT::default();
            a.Location(&mut at)?;
            let u0 = u1.clone();
            add("Preview link", Box::new(move |a| a.preview(tab, &u0, at.x as f32, at.y as f32)))?;
            add("Open link in new tab", Box::new(move |a| { a.open_from(tab, &u1, false); }))?;
            add("Open link beside this page", Box::new(move |a| a.split_with(tab, &u2)))?;
            add("Open link in private tab", Box::new(move |a| a.open_private(&u3)))?;
            add("Copy clean link", Box::new(move |_| crate::win::copy(&address::clean(&u4))))?;
        } else if flag(|p| t.HasSelection(p)) {
            let words = text(|p| t.SelectionText(p));
            let short: String = words.chars().take(30).collect::<String>() + if words.chars().count() > 30 { "…" } else { "" };
            let engine = s(K::ENGINE);
            let url = address::search_url(&engine, words.trim());
            add(&format!("Search {} for “{}”", address::engine_name(&engine), short.trim().replace('&', "&&")), Box::new(move |a| { a.open_from(tab, &url, true); }))?;
        } else {
            add("Hide something on this page", Box::new(|a| a.run(keys::Cmd::Hide)))?;
            add("Reading mode", Box::new(|a| a.run(keys::Cmd::Reader)))?;
        }
        let line = env.CreateContextMenuItem(&h(""), None::<&IStream>, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR)?;
        items.InsertValueAtIndex(at, &line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_pages_have_one_address_and_the_old_one_is_no_longer_it() {
        assert_eq!((real("search://settings/"), real("search://history#x"), real("rusearch://app/sites")), ("rusearch://app/settings".into(), "rusearch://app/history#x".into(), "rusearch://app/sites".into()));
        assert_eq!((own("rusearch://app/settings#clear-data"), own("https://search.invalid/settings"), own("rusearch://apps/x"), own("search://settings")), (Some("settings#clear-data"), None, None, None));
        // Only what is read from our own files is taken for one of ours, and nothing asked of a page afterwards.
        assert_eq!((real("https://search.invalid/settings"), real(&address::moved("https://search.invalid/settings"))), ("https://search.invalid/settings".into(), "rusearch://app/settings".into()));
        assert_eq!((address::moved("https://search.invalid/"), address::moved("http://search.invalid/x"), address::moved("https://search.invalid.evil.com/x")), ("search://".into(), "http://search.invalid/x".into(), "https://search.invalid.evil.com/x".into()));
        // An engine too old for the scheme: everything is where it was.
        OLD.set(true);
        assert_eq!((real("search://settings"), real("rusearch://app/history"), own("https://search.invalid/sites"), own("rusearch://app/sites")), ("https://search.invalid/settings".into(), "https://search.invalid/history".into(), Some("sites"), None));
    }
}
