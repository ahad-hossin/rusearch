#![windows_subsystem = "windows"]
//! Rusearch: a small, fast, quiet browser for Windows, on Chromium.

#[macro_use]
mod store;
mod address;
mod app;
mod blocker;
mod bookmarks;
mod card;
mod crx;
mod dns;
mod downloads;
mod draw;
mod exts;
mod filters;
mod history;
mod keys;
mod memory;
mod menu;
mod motion;
mod net;
mod omnibox;
mod pages;
mod panel;
mod popup;
mod preview;
mod profiles;
mod settings;
mod shield;
mod sites;
mod ubo;
mod web;
mod win;

use app::{post, with, App, HUB};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::*;

const HUB_CLASS: PCWSTR = w!("RusearchHub");

struct Args { data: PathBuf, urls: Vec<String>, run: Vec<String> }

/// rusearch [--data FOLDER] [--do COMMAND]… [address or file]…
fn args() -> Args {
    let mut a = Args { data: PathBuf::new(), urls: vec![], run: vec![] };
    let mut it = std::env::args_os().skip(1).map(|x| x.to_string_lossy().into_owned());
    while let Some(x) = it.next() {
        match x.as_str() {
            "--data" => a.data = it.next().map(PathBuf::from).unwrap_or_default(),
            "--do" => a.run.extend(it.next()),
            x if x.starts_with("--") => {}
            _ => a.urls.extend(address::from_arg(&x)),
        }
    }
    if a.data.as_os_str().is_empty() {
        // A folder called "data" beside the program makes it portable.
        let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("data"))).filter(|d| d.is_dir());
        a.data = beside.unwrap_or_else(|| PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Rusearch"));
    }
    a.data = std::path::absolute(&a.data).unwrap_or(a.data);
    a
}

unsafe extern "system" fn hub(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        app::WM_JOBS => app::drain(),
        app::WM_REMOTE => app::run_remote(lp.0),
        WM_TIMER => match wp.0 {
            app::T_SAVE => { let _ = KillTimer(Some(h), app::T_SAVE); post(App::save_session) }
            app::T_SWEEP => post(App::sweep),
            app::T_SUGGEST => post(App::suggest),
            app::T_EDGE => post(App::edge),
            app::T_HOVER => { let _ = KillTimer(Some(h), app::T_HOVER); post(App::expect) }
            app::T_QUIT => post(App::end),
            app::T_CYCLE => {
                use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
                if GetAsyncKeyState(VK_CONTROL.0 as i32) >= 0 { let _ = KillTimer(Some(h), app::T_CYCLE); post(App::cycle_done) }
            }
            _ => {}
        },
        WM_HOTKEY => post(|a| if let Some(w) = a.front() { win::raise(w); a.new_tab(w, false) }),
        WM_COPYDATA => {
            let c = &*(lp.0 as *const COPYDATASTRUCT);
            if c.dwData != 0x5255 || c.lpData.is_null() || c.cbData > 1 << 20 { return LRESULT(0); }
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(c.lpData as *const u8, c.cbData as usize)).into_owned();
            // First, or it would take the keyboard from a field one of these opens; the turns
            // in between are for raising, and for what being raised sets off.
            post(|a| if let Some(w) = a.front() { win::raise(w) });
            app::later(move || post(move |_| app::later(move || post(move |a| {
                let mut some = false;
                for line in text.lines() {
                    some = true;
                    if let Some(c) = line.strip_prefix("do ") { if let Some(c) = keys::by_id(c) { a.run(c) } }
                    else if let Some(u) = line.strip_prefix("open ") { a.open_in_front(u); }
                }
                if !some { if let Some(w) = a.front() { a.new_tab(w, false) } }
            }))));
            return LRESULT(1);
        }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    LRESULT(0)
}

static NOTE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// A fault below Rust: which one, and where, as offsets into the files they are in.
unsafe extern "system" fn fault(e: *const windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    use windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    use windows::Win32::System::LibraryLoader::*;
    let place = |at: *const std::ffi::c_void| {
        let mut m = HMODULE::default();
        let mut name = [0u16; 260];
        if GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, PCWSTR(at.cast()), &mut m).is_err() { return format!("{at:?}"); }
        let n = GetModuleFileNameW(Some(m), &mut name) as usize;
        let name = String::from_utf16_lossy(&name[..n]);
        format!("{}+{:x}", name.rsplit('\\').next().unwrap_or(""), at as usize - m.0 as usize)
    };
    if let (Some(r), Some(to)) = ((*e).ExceptionRecord.as_ref(), NOTE.get()) {
        let mut stack = [std::ptr::null_mut(); 40];
        let n = RtlCaptureStackBackTrace(0, &mut stack, None) as usize;
        let text = format!("Rusearch {}\nfault {:x} at {}\n{}\n", env!("CARGO_PKG_VERSION"), r.ExceptionCode.0, place(r.ExceptionAddress),
            stack[..n].iter().map(|a| place(*a)).collect::<Vec<_>>().join(" < "));
        let _ = std::fs::write(to, text);
    }
    0
}

/// Leaves a note of what went wrong, since the program has no other way to say it.
fn note_failures(data: PathBuf) {
    let _ = NOTE.set(data.join("crash.txt"));
    unsafe { windows::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter(Some(fault)); }
    std::panic::set_hook(Box::new(move |p| {
        let _ = std::fs::create_dir_all(&data);
        let _ = std::fs::write(data.join("crash.txt"), format!("Rusearch {}\n{p}\n", env!("CARGO_PKG_VERSION")));
    }));
}

fn name_of(data: &std::path::Path) -> HSTRING {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(data.to_string_lossy().to_lowercase().as_bytes());
    HSTRING::from(format!("Rusearch-{}", d[..8].iter().map(|b| format!("{b:02x}")).collect::<String>()))
}

fn main() {
    let mut a = std::env::args_os().skip(1);
    if a.next().is_some_and(|a| a == "--read-lists") { std::process::exit(a.next().map_or(1, |d| shield::read_lists(std::path::Path::new(&d)))) }
    trace!("begins");
    let args = args();
    note_failures(args.data.clone());
    let name = name_of(&args.data);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // Drag and drop into pages needs OLE.
        let _ = OleInitialize(None);
        let _one = CreateMutexW(None, false, &name);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // One Rusearch per data folder: hand over and leave. The other may still be starting, or quitting.
            for _ in 0..50 {
                if let Ok(h) = FindWindowExW(Some(HWND_MESSAGE), None, HUB_CLASS, &name) {
                    let text: String = args.run.iter().map(|c| format!("do {c}\n")).chain(args.urls.iter().map(|u| format!("open {u}\n"))).collect();
                    let c = COPYDATASTRUCT { dwData: 0x5255, cbData: text.len() as u32, lpData: text.as_ptr() as *mut _ };
                    let _ = AllowSetForegroundWindow(ASFW_ANY);
                    SendMessageW(h, WM_COPYDATA, Some(WPARAM(0)), Some(LPARAM(&c as *const _ as isize)));
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        let inst = GetModuleHandleW(None).unwrap_or_default();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(hub), hInstance: inst.into(), lpszClassName: HUB_CLASS, ..Default::default() });
        let Ok(h) = CreateWindowExW(WINDOW_EX_STYLE(0), HUB_CLASS, &name, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(inst.into()), None) else { return };
        HUB.store(h.0 as isize, Ordering::Relaxed);
    }

    let _ = std::fs::create_dir_all(&args.data);
    store::init(args.data.clone());
    if let Some(m) = store::read("settings.json").and_then(|x| serde_json::from_slice::<serde_json::Value>(&x).ok()) {
        if let Some(m) = m.as_object() {
            let mut m = m.clone();
            if let Some(k) = m.remove("shortcuts").as_ref().and_then(|k| k.as_object()) { keys::load(k) }
            settings::load(&m);
        }
    }
    net::set_proxy(&settings::s(settings::K::PROXY));
    panel::on_event(|e| post(move |a| a.panel_event(e)));
    panel::on_key(|vk| match web::key_action(vk) { Some(f) => { app::push(app::Job::App(f)); true } None => false });

    let mut a = App::new(args.data.clone());
    a.wipe_leftovers();
    a.renew_shield();
    // Chromium starts while the window is drawn, not after.
    let _ = dns::prepare(&args.data);
    web::start(&args.data);
    app::install(a);
    post(move |a| {
        a.restore_session(args.urls);
        win::hotkey();
        for c in args.run { if let Some(c) = keys::by_id(&c) { a.run(c) } }
    });

    let mut m = MSG::default();
    unsafe {
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    let _ = with(|a| a.downloads.save());
    drop(app::uninstall());
    web::drop_env();
    store::flush();
    if app::restarting() {
        if let Ok(e) = std::env::current_exe() {
            // The mutex goes with this process; the new one waits for it.
            let _ = std::process::Command::new(e).arg("--data").arg(store::dir()).spawn();
        }
    }
}
