//! The browser itself: windows, tabs, spaces, and what every command does.
//!
//! One thread owns it. Anything Windows or Chromium says is queued and run one
//! at a time, so nothing can re-enter it half way through a change.

use crate::bookmarks::Bookmarks;
use crate::downloads::Downloads;
use crate::history::History;
use crate::keys::Cmd;
use crate::omnibox::{self, OpenTab, Row, RowKind};
use crate::panel::{self, Mode};
use crate::settings::{self, b, i, is, l, s, K};
use crate::sites::Sites;
use crate::web::{self, NewWindow, View};
use crate::win::{self, Win};
use crate::{address, draw, profiles, shield, store};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::*;

pub enum Job {
    App(Box<dyn FnOnce(&mut App)>),
    /// Runs with the app free: menus, dialogs, anything that pumps messages.
    Free(Box<dyn FnOnce()>),
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static QUEUE: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
    static WOKEN: Cell<bool> = const { Cell::new(false) };
}
pub static HUB: AtomicIsize = AtomicIsize::new(0);
pub const WM_JOBS: u32 = WM_APP + 1;
pub const WM_REMOTE: u32 = WM_APP + 2;
pub const T_SAVE: usize = 1;
pub const T_SWEEP: usize = 2;
pub const T_SUGGEST: usize = 3;
pub const T_CYCLE: usize = 4;
pub const T_EDGE: usize = 5;
pub const T_QUIT: usize = 6;
pub const T_HOVER: usize = 7;

pub fn hub() -> HWND { HWND(HUB.load(Ordering::Relaxed) as *mut _) }
pub fn post(f: impl FnOnce(&mut App) + 'static) { push(Job::App(Box::new(f))) }
pub fn later(f: impl FnOnce() + 'static) { push(Job::Free(Box::new(f))) }
pub fn push(j: Job) {
    QUEUE.with_borrow_mut(|q| q.push_back(j));
    if !WOKEN.replace(true) { unsafe { let _ = PostMessageW(Some(hub()), WM_JOBS, WPARAM(0), LPARAM(0)); } }
}
type Remote = Box<dyn FnOnce(&mut App) + Send>;
/// From any thread.
pub fn post_remote(f: impl FnOnce(&mut App) + Send + 'static) {
    let p = Box::into_raw(Box::new(Box::new(f) as Remote));
    unsafe { if PostMessageW(Some(hub()), WM_REMOTE, WPARAM(0), LPARAM(p as isize)).is_err() { drop(Box::from_raw(p)); } }
}
pub fn run_remote(p: isize) {
    let f = unsafe { *Box::from_raw(p as *mut Remote) };
    post(f);
}
pub fn drain() {
    WOKEN.set(false);
    // A batch at a time, so a page that never stops talking can't hold up painting.
    for _ in 0..256 {
        let Some(j) = QUEUE.with_borrow_mut(|q| q.pop_front()) else { return };
        match j {
            Job::Free(f) => f(),
            Job::App(f) => APP.with(|a| match a.try_borrow_mut() {
                Ok(mut a) => if let Some(a) = a.as_mut() { f(a) },
                Err(_) => QUEUE.with_borrow_mut(|q| q.push_front(Job::App(f))),
            }),
        }
    }
    if !WOKEN.replace(true) { unsafe { let _ = PostMessageW(Some(hub()), WM_JOBS, WPARAM(0), LPARAM(0)); } }
}
/// Runs with the app now, or not at all if it is busy.
pub fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> { APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f))) }
pub fn install(a: App) { APP.set(Some(a)) }
pub fn uninstall() -> Option<App> { APP.take() }

pub fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

pub struct Tab {
    pub id: u32,
    pub win: isize,
    pub space: u32,
    pub url: String,
    pub title: String,
    pub name: String,
    pub pinned: bool,
    pub private: bool,
    pub view: Option<View>,
    pub making: bool,
    /// May tell you of things while out of sight.
    pub alerts: bool,
    /// 0 when at rest, else how far along in percent.
    pub loading: u8,
    pub sound: bool,
    pub muted: bool,
    /// When it was last in front.
    pub seen: u64,
    pub opener: Option<u32>,
    pub scroll: Option<(i64, i64)>,
    /// Addresses behind this one, from before the page was unloaded.
    pub past: Vec<String>,
    pub typed: bool,
    by_hand: bool,
    /// The http address https is being tried in place of, and which load that is.
    upgraded: Option<(String, u64)>,
    picking: bool,
    pub newwin: Option<NewWindow>,
    crashed: bool,
    zoom_set: f64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Space {
    pub id: u32, pub name: String,
    /// Chromium's name for its sign-ins, and where its bookmarks and history are. "" is the first profile's.
    pub profile: String,
    /// "#rrggbb", or "" for one picked by its number.
    #[serde(skip_serializing_if = "String::is_empty")] pub colour: String,
    /// A file in the avatars folder, or "".
    #[serde(skip_serializing_if = "String::is_empty")] pub picture: String,
}

/// What a profile keeps for itself.
#[derive(Default)]
pub struct Own { pub history: History, pub bookmarks: Bookmarks, pub top: Vec<(String, String)> }

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Kept { url: String, #[serde(skip_serializing_if = "String::is_empty")] title: String, #[serde(skip_serializing_if = "String::is_empty")] name: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")] pinned: bool, space: u32, #[serde(skip_serializing_if = "Vec::is_empty")] past: Vec<String>, seen: u64 }

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct KeptWin { rect: [i32; 4], max: bool, space: u32, tabs: Vec<Kept>, active: BTreeMap<u32, usize>, splits: Vec<(Vec<usize>, Vec<f32>)> }

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Session { spaces: Vec<Space>, wins: Vec<KeptWin> }

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct State { pub shielded: HashSet<String>, pub ublock: HashMap<String, crate::blocker::Added>, pub ublock_ids: HashMap<String, String>,
    /// Where the extensions you loaded from a folder are, and the icons you put away.
    pub ext_dirs: HashMap<String, String>, pub ext_hidden: HashSet<String>, wipe: HashSet<String>, wipe_what: Vec<String>,
    /// Profiles removed, whose folders Chromium still had open.
    gone: Vec<String> }

pub enum Ask { Rename(u32), NewSpace, RenameSpace(u32) }

pub struct Panel { pub win: isize, pub mode: Mode, tab: u32, rows: Vec<Row>, ask: Option<Ask>, typed: String, suggestions: Vec<String>, new_tab: bool }

pub struct App {
    pub data: PathBuf,
    pub wins: Vec<Win>,
    pub tabs: HashMap<u32, Tab>,
    pub spaces: Vec<Space>,
    next: u32,
    /// By the profile whose files they are, once it has been looked at.
    own: HashMap<String, Own>,
    none: Own,
    pictures: HashMap<String, Option<Rc<draw::Bitmap>>>,
    pub sites: Sites,
    pub downloads: Downloads,
    pub closed: VecDeque<Kept>,
    pub icons: HashMap<String, Option<Rc<draw::Bitmap>>>,
    pub wall: Option<(String, Option<draw::Bitmap>)>,
    pub panel: Option<Panel>,
    pub failure: Option<String>,
    pub needs_restart: bool,
    pub state: State,
    /// Counts the times the blocker was asked to be written, so an old answer can't undo a new one.
    shield_turn: u32,
    shield_stale: bool,
    shield_plain: bool,
    /// Written again while it was going into these profiles.
    shield_again: HashSet<String>,
    shield_failed: HashMap<String, u8>,
    pub previews: Vec<crate::preview::Preview>,
    pub memory: crate::memory::Memory,
    /// The Settings page itself is doing the changing.
    pub from_page: bool,
    /// Profiles looked at for uBlock Origin since the program began.
    pub ublock: crate::blocker::Work,
    shield_ready: bool,
    /// Pages opened before the blocker was written.
    early: Vec<u32>,
    waiting: HashMap<String, Vec<u32>>,
    /// The order Ctrl+Tab walks while Ctrl is down.
    cycle: Option<(isize, Vec<u32>, usize)>,
    used: HashSet<String>,
    quitting: bool,
    clearing: usize,
    pub find: Option<(u32, ICoreWebView2Find)>,
    find_term: String,
    /// A file that was there and couldn't be read is not saved over: state.json, session.json.
    keep: (bool, bool),
    /// The profile each page being made was asked for.
    asked: HashMap<u32, String>,
    /// What Chromium has in each profile, for the toolbar.
    pub exts: HashMap<String, Vec<crate::exts::Ext>>,
    pub popup: Option<crate::popup::Popup>,
    /// The extension whose popup closed last, and when.
    pub popup_gone: Option<(String, std::time::Instant)>,
}

impl App {
    pub fn new(data: PathBuf) -> App {
        let (state, keep) = read_or_keep::<State>("state.json");
        App {
            keep: (keep, false), asked: HashMap::new(),
            data, wins: vec![], tabs: HashMap::new(), spaces: vec![Space { id: 1, name: "Home".into(), ..Default::default() }], next: 1,
            own: HashMap::new(), none: Own::default(), pictures: HashMap::new(), sites: Sites::load(), downloads: Downloads::load(), closed: VecDeque::new(),
            icons: HashMap::new(), wall: None, panel: None, failure: None, needs_restart: false, state,
            shield_turn: 0, shield_stale: false, shield_plain: false, shield_again: HashSet::new(), shield_failed: HashMap::new(), previews: vec![], memory: Default::default(), from_page: false, ublock: Default::default(), shield_ready: false, early: vec![], waiting: HashMap::new(), cycle: None, used: HashSet::new(), quitting: false, clearing: 0, find: None, find_term: String::new(), exts: HashMap::new(), popup: None, popup_gone: None,
        }
    }

    /// Clears what a quit couldn't, before Chromium opens the files.
    pub fn wipe_leftovers(&mut self) {
        if self.state.wipe.is_empty() { return; }
        for p in std::mem::take(&mut self.state.wipe) {
            if !p.is_empty() && !profiles::valid(&p) { continue; }
            let dir = self.data.join("EBWebView").join(profiles::folder(&p));
            for what in &self.state.wipe_what {
                let parts: &[&str] = match what.as_str() {
                    "cookies" => &["Network", "Local Storage", "Session Storage", "IndexedDB", "Service Worker", "File System", "WebStorage", "shared_proto_db"],
                    "cache" => &["Cache", "Code Cache", "GPUCache", "DawnCache"],
                    _ => &[],
                };
                for x in parts { let _ = std::fs::remove_dir_all(dir.join(x)); }
            }
        }
        self.save_state();
    }
    pub fn save_state(&self) { if self.keep.0 { return; } if let Ok(v) = serde_json::to_vec(&self.state) { store::write("state.json", v) } }
    pub fn save_settings(&self) {
        let mut m = settings::dump();
        let k = crate::keys::dump();
        if !k.is_empty() { m.insert("shortcuts".into(), k.into()); }
        if let Ok(v) = serde_json::to_vec_pretty(&m) { store::write("settings.json", v) }
    }

    // ---- looking things up

    pub fn win(&self, h: isize) -> Option<&Win> { self.wins.iter().find(|w| w.id == h) }
    pub fn win_mut(&mut self, h: isize) -> Option<&mut Win> { self.wins.iter_mut().find(|w| w.id == h) }
    pub fn front(&self) -> Option<isize> {
        let f = unsafe { GetForegroundWindow() }.0 as isize;
        self.wins.iter().find(|w| w.id == f).or_else(|| self.wins.iter().max_by_key(|w| w.used)).map(|w| w.id)
    }
    pub fn active(&self, h: isize) -> Option<u32> { let w = self.win(h)?; w.active.get(&w.space).copied() }
    pub fn current(&self) -> Option<u32> { self.active(self.front()?) }
    pub fn view_mut(&mut self, t: u32) -> Option<&mut View> { self.tabs.get_mut(&t)?.view.as_mut() }
    pub fn view(&self, t: u32) -> Option<&View> { self.tabs.get(&t)?.view.as_ref() }
    /// The window's tabs in this space, pinned first, in order.
    pub fn row(&self, w: &Win) -> Vec<u32> {
        let mine = |p: bool| w.order.iter().copied().filter(move |t| self.tabs.get(t).is_some_and(|t| t.space == w.space && t.pinned == p));
        mine(true).chain(mine(false)).collect()
    }
    fn tabs_of(&self, h: isize) -> Vec<u32> { self.win(h).map(|w| self.row(w)).unwrap_or_default() }
    /// The pages side by side with this one, itself included.
    pub fn panes(&self, h: isize) -> (Vec<u32>, Vec<f32>) {
        let (Some(w), Some(t)) = (self.win(h), self.active(h)) else { return (vec![], vec![]) };
        w.splits.iter().find(|(s, _)| s.contains(&t)).cloned().unwrap_or((vec![t], vec![1.0]))
    }
    pub fn profile_of(&self, t: u32) -> String {
        self.tabs.get(&t).and_then(|t| self.spaces.iter().find(|s| s.id == t.space)).map(|s| s.profile.clone()).unwrap_or_default()
    }
    pub fn label(&self, t: &Tab) -> String {
        if !t.name.is_empty() { t.name.clone() }
        else if !t.title.is_empty() { t.title.clone() }
        else if t.url.is_empty() { if t.private { "Private tab".into() } else { "New tab".into() } }
        else { address::pretty(&t.url) }
    }
    pub fn shown_url(url: &str) -> String {
        web::own(url).map(|n| format!("search://{n}")).unwrap_or_else(|| url.to_string())
    }
    pub fn refresh_top(&mut self) { for o in self.own.values_mut() { o.top = tops(&o.history) } }

    // ---- what each profile keeps

    /// Where a profile's bookmarks and history are. The first profile's are the files without a name, whatever Chromium calls it.
    fn key(&self, profile: &str) -> String { profiles::key(self.spaces.first().map_or("", |s| &s.profile), profile) }
    /// Another profile with the same bookmarks and history as this one.
    fn sharer(&self, id: u32) -> Option<&Space> {
        let all: Vec<&str> = self.spaces.iter().map(|s| &*s.profile).collect();
        profiles::sharer(&all, self.spaces.iter().position(|s| s.id == id)?).map(|n| &self.spaces[n])
    }
    fn space_key(&self, space: u32) -> String { self.key(self.spaces.iter().find(|s| s.id == space).map_or("", |s| &s.profile)) }
    pub fn key_of(&self, t: u32) -> String { self.space_key(self.tabs.get(&t).map_or(0, |t| t.space)) }
    pub fn key_in(&self, h: isize) -> String { self.space_key(self.win(h).map_or(0, |w| w.space)) }
    /// Reads them the first time they are wanted. Nothing is ever written that wasn't read here first.
    fn need(&mut self, key: &str) -> &mut Own {
        self.own.entry(key.to_string()).or_insert_with(|| { let history = History::load(key); Own { top: tops(&history), history, bookmarks: Bookmarks::load(key) } })
    }
    /// The window's profile, for drawing: empty until it has been read.
    pub fn own_in(&self, h: isize) -> &Own { self.own.get(&self.key_in(h)).unwrap_or(&self.none) }
    pub fn own_of(&self, t: u32) -> &Own { self.tabs.get(&t).and_then(|_| self.own.get(&self.key_of(t))).unwrap_or(&self.none) }
    pub fn own_in_mut(&mut self, h: isize) -> &mut Own { let k = self.key_in(h); self.need(&k) }
    /// A tab that is gone has no profile, and least of all the first one: what was meant for it goes nowhere.
    pub fn own_of_mut(&mut self, t: u32) -> &mut Own {
        if !self.tabs.contains_key(&t) { self.none = Own::default(); return &mut self.none; }
        let k = self.key_of(t);
        self.need(&k)
    }
    /// The closed tabs of a profile can no longer be opened again.
    pub fn forget_closed(&mut self, key: &str) {
        let mine: Vec<u32> = self.spaces.iter().filter(|s| self.key(&s.profile) == key).map(|s| s.id).collect();
        self.closed.retain(|c| !mine.contains(&c.space));
    }
    /// Every profile's history, read for the moment where it isn't in use.
    fn every_history(&mut self, f: impl Fn(&mut History)) {
        let keys: HashSet<String> = self.spaces.iter().map(|s| self.key(&s.profile)).collect();
        for k in keys { match self.own.get_mut(&k) { Some(o) => f(&mut o.history), None => f(&mut History::load(&k)) } }
    }
    /// Forgets what is older than the settings keep, in every profile.
    fn prune(&mut self) {
        let days = i(K::HISTORY_DAYS);
        if days > 0 { self.every_history(|h| h.prune(days as u32, now())); self.refresh_top() }
    }
    fn fresh(&self) -> String {
        profiles::fresh(now(), |p| self.spaces.iter().any(|s| profiles::same(&s.profile, p)) || self.state.gone.iter().any(|g| profiles::same(g, p)) || self.data.join("EBWebView").join(profiles::folder(p)).exists())
    }
    /// What a session file says of profiles is put right before any of it names a file.
    fn mend_spaces(&mut self) {
        for n in 0..self.spaces.len() {
            let p = self.spaces[n].profile.clone();
            // Two spellings of one name would be two lists written to one file.
            let first = self.spaces[..n].iter().find(|s| profiles::same(&s.profile, &p)).map(|s| s.profile.clone());
            let s = &mut self.spaces[n];
            if let Some(f) = first { s.profile = f }
            if profiles::colour(&s.colour).is_none() { s.colour.clear() }
            if !profiles::picture(&s.picture) { s.picture.clear() }
            // One that can't name a file gets a name that can, and so starts empty rather than as the first profile.
            if !p.is_empty() && !profiles::valid(&p) { self.spaces[n].profile = self.fresh() }
        }
    }
    /// Profiles whose files or folder are here and that no session names come back, under the only name left of them.
    fn adopt_strays(&mut self) {
        let names = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let known: Vec<&str> = self.spaces.iter().map(|s| &*s.profile).chain(self.state.gone.iter().map(|g| &**g)).collect();
        for p in profiles::strays(&names(self.data.clone()), &names(self.data.join("EBWebView")), &known) {
            let id = self.spaces.iter().map(|s| s.id).max().unwrap_or(0) + 1;
            self.spaces.push(Space { id, name: format!("Profile {id}"), profile: p, ..Default::default() });
        }
    }
    /// The Chromium profile a tab's page is in, if it is the one the tab should have. Asked before anything is cleared or deleted there.
    fn profile_at(&self, t: u32) -> Option<ICoreWebView2Profile> {
        let (p, want) = (self.view(t)?.profile()?, self.profile_of(t));
        let name = web::text(|x| unsafe { p.ProfileName(x) });
        // The first profile has no name, unless Chromium gives it its folder's.
        (if want.is_empty() { name.is_empty() || profiles::same(&name, "Default") } else { profiles::same(&name, &want) }).then_some(p)
    }
    /// Deletes what Chromium kept for the profiles removed last time, before it opens anything.
    fn sweep_gone(&mut self) {
        if self.state.gone.is_empty() { return; }
        let gone = std::mem::take(&mut self.state.gone);
        for p in gone {
            // A name is never given twice, but the file is only a file: look again.
            if !profiles::ours(&p) || self.spaces.iter().any(|s| profiles::same(&s.profile, &p)) { continue; }
            let dir = self.data.join("EBWebView").join(profiles::folder(&p));
            let _ = std::fs::remove_dir_all(&dir);
            if dir.exists() { self.state.gone.push(p) }
        }
        self.save_state();
    }

    // ---- profiles

    pub fn space_colour(&self, id: u32) -> u32 {
        const AUTO: [u32; 8] = [0x4f8ef7, 0xe5534b, 0x3fb950, 0xd29922, 0xa371f7, 0xdb61a2, 0x2bb3a3, 0xf0883e];
        self.spaces.iter().find(|s| s.id == id).and_then(|s| profiles::colour(&s.colour)).unwrap_or(AUTO[id as usize % AUTO.len()])
    }
    pub fn space_picture(&mut self, id: u32) -> Option<Rc<draw::Bitmap>> {
        let name = self.spaces.iter().find(|s| s.id == id).map(|s| s.picture.clone()).filter(|n| profiles::picture(n))?;
        if let Some(p) = self.pictures.get(&name) { return p.clone(); }
        let p = store::read(&avatar(&name)).and_then(|x| draw::Bitmap::decode(&x, 96)).map(Rc::new);
        self.pictures.insert(name, p.clone());
        p
    }
    /// "#rrggbb", or "" for the one it had by itself.
    pub fn set_space_colour(&mut self, id: u32, colour: &str) {
        if !colour.is_empty() && profiles::colour(colour).is_none() { return; }
        if let Some(s) = self.spaces.iter_mut().find(|s| s.id == id) { s.colour = colour.into() }
        self.spaces_changed();
    }
    /// Keeps a copy of the picture, if it is one. None takes the picture away.
    pub fn set_space_picture(&mut self, id: u32, from: Option<&Path>) {
        let Some(at) = self.spaces.iter().position(|s| s.id == id) else { return };
        let mut name = String::new();
        if let Some(from) = from {
            let ext = from.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if !std::fs::metadata(from).is_ok_and(|m| m.len() <= 16 << 20) { return; }
            let Ok(bytes) = std::fs::read(from) else { return };
            let Some(pic) = draw::Bitmap::decode(&bytes, 96) else { return };
            name = (now()..).map(|n| format!("{n}.{ext}")).find(|n| !self.spaces.iter().any(|s| s.picture == *n) && !self.data.join(avatar(n)).exists()).unwrap_or_default();
            if !profiles::picture(&name) { return; }
            store::write(&avatar(&name), bytes);
            self.pictures.insert(name.clone(), Some(Rc::new(pic)));
        }
        let old = std::mem::replace(&mut self.spaces[at].picture, name);
        self.drop_picture(&old);
        self.spaces_changed();
    }
    fn drop_picture(&mut self, name: &str) {
        if !profiles::picture(name) || self.spaces.iter().any(|s| s.picture == name) { return; }
        store::remove(&avatar(name));
        self.pictures.remove(name);
    }
    fn spaces_changed(&mut self) { for w in &self.wins { win::invalidate(w.id) } self.dirty() }
    pub fn new_profile(&mut self) { self.ask(Ask::NewSpace, "", "Name the profile") }
    /// Whether it shares its sign-ins, bookmarks and history with another, and so can be given its own.
    pub fn can_own(&self, id: u32) -> bool {
        self.spaces.first().is_some_and(|f| f.id != id) && self.sharer(id).is_some()
    }
    /// Asks, then gives it its own sign-ins, bookmarks and history. There is no way back, and nothing to lose either.
    pub fn own_profile(&mut self, id: u32) {
        let (Some(h), true) = (self.front(), self.can_own(id)) else { return };
        let name = self.spaces.iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_default();
        let text = format!("Give \u{201c}{name}\u{201d} its own sign-ins, bookmarks and history?\n\nIt starts empty and signed out. Nothing is deleted: what it shares now stays with the other profiles.");
        later(move || if win::confirm(h, &text) { post(move |a| a.make_own(id)) });
    }
    fn make_own(&mut self, id: u32) {
        if !self.can_own(id) { return; }
        let p = self.fresh();
        if let Some(s) = self.spaces.iter_mut().find(|s| s.id == id) { s.profile = p }
        // Its pages load again, as the new profile.
        for t in self.tabs.values_mut().filter(|t| t.space == id) { if let Some(v) = t.view.take() { v.close() } }
        for h in self.wins.iter().map(|w| w.id).collect::<Vec<_>>() { self.wake_panes(h) }
        self.save_now();
    }
    /// What to ask before removing it. None for the first profile, which stays.
    pub fn removal_text(&self, id: u32) -> Option<String> {
        let s = self.spaces.iter().skip(1).find(|s| s.id == id)?;
        let tabs = self.tabs.values().filter(|t| t.space == id && !t.url.is_empty()).count();
        let open = match tabs { 0 => String::new(), 1 => "Its tab closes. ".into(), n => format!("Its {n} tabs close. ") };
        Some(match self.sharer(id) {
            Some(o) => format!("Remove the profile \u{201c}{}\u{201d}?\n\n{open}Its bookmarks, history, sign-ins and extensions stay, since \u{201c}{}\u{201d} shares them.", s.name, o.name),
            None => format!("Remove the profile \u{201c}{}\u{201d}?\n\n{open}Its bookmarks, history, sign-ins and extensions are deleted for good. This can\u{2019}t be undone.", s.name),
        })
    }
    pub fn ask_remove(&mut self, id: u32) {
        let (Some(h), Some(text)) = (self.front(), self.removal_text(id)) else { return };
        later(move || if win::confirm(h, &text) { post(move |a| a.remove_profile(id)) });
    }
    /// Closes its tabs and deletes what it kept, unless another profile keeps the same.
    pub fn remove_profile(&mut self, id: u32) {
        if self.removal_text(id).is_none() { return; }
        let Some(s) = self.spaces.iter().find(|s| s.id == id).cloned() else { return };
        let p = s.profile;
        // Its sign-ins are its own when no other has the name; its bookmarks and history when no other has the files.
        let alone = profiles::valid(&p) && self.sharer(id).is_none() && !self.spaces.iter().any(|o| o.id != id && profiles::same(&o.profile, &p));
        let chromium = self.tabs.values().filter(|t| t.space == id && !t.private && alone && profiles::ours(&p))
            .find_map(|t| windows::core::Interface::cast::<ICoreWebView2Profile8>(&self.profile_at(t.id)?).ok());
        self.delete_space(id);
        self.closed.retain(|k| k.space != id);
        self.drop_picture(&s.picture);
        if alone {
            self.own.remove(&p);
            self.exts.remove(&p);
            for (base, ext) in [("bookmarks", "json"), ("history", "log")] { if let Some(f) = profiles::file(base, ext, &p) { store::remove(&f) } }
            self.state.shielded.remove(&p);
            self.state.ublock.remove(&p);
            self.state.wipe.remove(&p);
            self.used.remove(&p);
            self.waiting.remove(&p);
            self.shield_again.remove(&p);
            self.shield_failed.remove(&p);
            if profiles::ours(&p) {
                if let Some(c) = chromium { unsafe { let _ = c.Delete(); } }
                // Chromium may still hold the folder: what is left of it goes at the next start.
                self.state.gone.push(p);
            }
            self.save_state();
        }
        // So that no start finds the profile in the session with its files gone.
        self.save_now();
    }

    pub fn repaint(&self, h: isize) { win::invalidate(h) }
    pub fn repaint_tab(&self, t: u32) { win::invalidate(self.home_of(t)) }
    pub fn dirty(&self) { unsafe { SetTimer(Some(hub()), T_SAVE, 1500, None); } }

    // ---- engine

    pub fn engine_up(&mut self) {
        self.failure = None;
        // Asked for before the engine said where our pages are.
        for t in self.tabs.values_mut() { t.url = web::real(&t.url) }
        for w in self.wins.iter().map(|w| w.id).collect::<Vec<_>>() { self.wake_panes(w); }
    }
    pub fn engine_failed(&mut self, why: String) {
        self.failure = Some(why);
        for w in &self.wins { win::invalidate(w.id) }
    }
    /// Chromium's own process went away: everything is made again.
    pub fn engine_lost(&mut self) {
        for t in self.tabs.values_mut() { if let Some(v) = t.view.take() { v.close() } t.making = false; t.loading = 0; }
        self.find = None;
        self.asked.clear();
        self.waiting.clear();
        self.popup_close();
        self.exts.clear();
        web::drop_env();
        web::start(&self.data);
    }
    pub fn crashed(&mut self, t: u32) {
        let front = self.shown(t);
        if let Some(tab) = self.tabs.get_mut(&t) {
            if let Some(v) = tab.view.take() { v.close() }
            tab.loading = 0;
            // One reload; a page that dies again stays down until asked.
            let again = std::mem::replace(&mut tab.crashed, true);
            if front && !again { self.ensure(t) }
        }
        self.repaint_tab(t);
    }
    pub fn shown(&self, t: u32) -> bool {
        let t = self.preview_parent(t).unwrap_or(t);
        self.tabs.get(&t).is_some_and(|tab| self.panes(tab.win).0.contains(&t))
    }

    /// Gives a tab its page, if it has an address and no page yet.
    pub fn ensure(&mut self, t: u32) {
        if web::env().is_none() { return; }
        let profile = self.profile_of(t);
        let Some(tab) = self.tabs.get_mut(&t) else { return };
        if tab.view.is_some() || tab.making || (tab.url.is_empty() && tab.newwin.is_none()) { return; }
        tab.making = true;
        tab.loading = 10;
        let private = tab.private;
        web::create(t, HWND(self.home_of(t) as *mut _), &profile, private);
        self.asked.insert(t, profile.clone());
        self.used.insert(profile);
    }
    pub fn view_failed(&mut self, t: u32, why: String) {
        if let Some(tab) = self.tabs.get_mut(&t) {
            tab.making = false;
            tab.loading = 0;
            if let Some((_, d)) = tab.newwin.take() { unsafe { let _ = d.Complete(); } }
        }
        self.failure = Some(why);
        self.repaint_tab(t);
    }
    pub fn attach(&mut self, t: u32, ctl: ICoreWebView2Controller, host: HWND) {
        let Some(tab) = self.tabs.get_mut(&t) else { unsafe { let _ = ctl.Close(); } let host = host.0 as isize; later(move || unsafe { let _ = DestroyWindow(HWND(host as *mut _)); }); return };
        tab.making = false;
        // The tab went to another profile while its page was being made: that page is the wrong one.
        if self.asked.remove(&t).is_some_and(|p| p != self.profile_of(t)) {
            unsafe { let _ = ctl.Close(); }
            let host = host.0 as isize;
            later(move || unsafe { let _ = DestroyWindow(HWND(host as *mut _)); });
            return self.ensure(t);
        }
        let Some(tab) = self.tabs.get_mut(&t) else { return };
        let mut v = match View::new(t, ctl, host, tab.private) { Ok(v) => v, Err(e) => return self.view_failed(t, e.to_string()) };
        v.filter();
        if v.soft {
            if let Some(js) = shield::script(&shield::Config::from_settings(vec![])) { v.at_start(t, &js) }
        }
        for js in self.sites.scripts() { v.at_start(t, &js) }
        if let Some(js) = crate::preview::script(tab.pinned) { v.at_start(t, &js) }
        if b(K::LITE) { v.at_start(t, crate::preview::MEMORY) }
        if tab.muted { v.mute(true) }
        tab.view = Some(v);
        let win = tab.win;
        let p = self.profile_of(t);
        if !self.exts.contains_key(&p) { self.exts_refresh(&p) }
        self.begin(t);
        self.place(win);
        if self.current().map(|c| self.over(c)) == Some(t) && self.panel.is_none() { if let Some(v) = self.view(t) { v.focus() } }
        self.sweeping();
        self.repaint(win);
    }
    pub fn script_in(&mut self, t: u32) {
        if let Some(v) = self.view(t) { v.coming.set(v.coming.get().saturating_sub(1)) }
        self.begin(t);
    }
    /// The first page, once everything that belongs in it is in place.
    fn begin(&mut self, t: u32) {
        let Some(v) = self.view_mut(t).filter(|v| !v.begun && v.coming.get() == 0) else { return };
        v.begun = true;
        let soft = v.soft;
        if let Some((a, d)) = self.tabs.get_mut(&t).and_then(|t| t.newwin.take()) {
            if let Some(v) = self.view(t) {
                unsafe { let _ = a.SetNewWindow(&v.web); let _ = a.SetHandled(true); let _ = d.Complete(); }
            }
        } else if soft { self.load(t) } else { self.guard(t) }
    }
    fn load(&mut self, t: u32) {
        let Some(tab) = self.tabs.get(&t) else { return };
        if let Some(v) = &tab.view { v.go(&tab.url); }
    }

    // ---- blocking

    fn shield_dir(&self) -> PathBuf { self.data.join("shield") }
    /// Puts the blocker into this page's profile before its first load.
    fn guard(&mut self, t: u32) {
        trace!("tab {t}: ready, rules ready {}", self.shield_ready);
        let profile = self.profile_of(t);
        let want = shield::needed(&shield::Config::from_settings(vec![]));
        if self.state.shielded.contains(&profile) == want { self.load(t); return self.ublock_check(t); }
        if !self.shield_ready { self.early.push(t); return; }
        if let Some(w) = self.waiting.get_mut(&profile) { w.push(t); return; }
        self.waiting.insert(profile.clone(), vec![t]);
        self.install_shield(t, profile);
    }
    fn install_shield(&mut self, t: u32, profile: String) {
        let want = shield::needed(&shield::Config::from_settings(vec![]));
        let Some(p) = self.view(t).and_then(|v| v.profile()).and_then(|p| windows::core::Interface::cast::<ICoreWebView2Profile7>(&p).ok()) else { return self.guarded(profile, want, false) };
        let dir = web::h(&self.shield_dir().to_string_lossy());
        let r = unsafe {
            if want {
                let name = profile.clone();
                p.AddBrowserExtension(&dir, &webview2_com::ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |r, _| { let ok = r.is_ok(); post(move |a| a.guarded(name, true, ok)); Ok(()) })))
            } else {
                let name = profile.clone();
                p.GetBrowserExtensions(&webview2_com::ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_, list| {
                    if let Some(list) = list {
                        for e in extensions_in(&list) {
                            if web::text(|p| e.Name(p)) == "Rusearch Shield" { let _ = e.Remove(&webview2_com::BrowserExtensionRemoveCompletedHandler::create(Box::new(|_| Ok(())))); }
                        }
                    }
                    post(move |a| a.guarded(name, false, true));
                    Ok(())
                })))
            }
        };
        if r.is_err() { self.guarded(profile, want, false) }
    }
    fn shield_retry(&mut self, profile: String) {
        let live = self.tabs.values().filter(|t| t.view.as_ref().is_some_and(|v| !v.soft)).map(|t| t.id).find(|t| self.profile_of(*t) == profile);
        // With no page left there is nothing to put it in for: the next one asks.
        match live { Some(t) => self.install_shield(t, profile), None => { self.waiting.remove(&profile); } }
    }
    /// It was asked to go in, or with `want` false to come out, and that worked or didn't.
    fn guarded(&mut self, profile: String, want: bool, ok: bool) {
        trace!("our extension: wanted {want}, done {ok}");
        let on = want && ok;
        if on { self.state.shielded.insert(profile.clone()); } else { self.state.shielded.remove(&profile); }
        self.save_state();
        // The settings may have changed again meanwhile. Coming out as asked is no refusal.
        let again = self.shield_again.remove(&profile);
        if ok { self.shield_failed.remove(&profile); }
        // Chromium may have read the files as they were being written. Three times is a no.
        let modern = crate::blocker::major() >= 119;
        if want && !ok && modern && !again {
            let n = self.shield_failed.entry(profile.clone()).or_default();
            *n += 1;
            if *n < 3 {
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(700));
                    post_remote(move |a| a.shield_retry(profile));
                });
                return;
            }
        }
        if again || want != shield::needed(&shield::Config::from_settings(vec![])) {
            let live = self.tabs.values().filter(|t| t.view.as_ref().is_some_and(|v| !v.soft)).map(|t| t.id).find(|t| self.profile_of(*t) == profile);
            if let Some(t) = live { self.waiting.entry(profile.clone()).or_default(); return self.install_shield(t, profile) }
        }
        let refused = want && !ok;
        let own = is(K::BLOCKER, "builtin") && b(K::SHIELD);
        if refused && own && !self.shield_plain && modern {
            // One expression Chromium won't have, and it takes none of the rules.
            self.shield_plain = true;
            self.shield_ready = false;
            self.early.extend(self.waiting.remove(&profile).unwrap_or_default());
            return self.renew_shield();
        }
        if refused && shield::needed(&shield::Config::from_settings(vec![])) {
            trace!("our extension is refused");
            // This Chromium won't take the extension, so the pages are looked after from here.
            let js = shield::script(&shield::Config::from_settings(vec![]));
            let these: Vec<u32> = self.tabs.keys().copied().filter(|t| self.profile_of(*t) == profile).collect();
            for t in these {
                let Some(v) = self.tabs.get_mut(&t).and_then(|t| t.view.as_mut()).filter(|v| !v.soft) else { continue };
                v.soft = true;
                v.filter();
                if let Some(js) = &js { v.at_start(t, js) }
            }
        }
        for t in self.waiting.remove(&profile).unwrap_or_default() { self.load(t); self.ublock_check(t) }
    }
    /// Writes the blocker again from the settings, and swaps it in where it is running.
    /// Reading lists and writing rules takes a while, so another thread does it. The lists
    /// themselves are on disk, and in memory only as long as that takes.
    pub fn renew_shield(&mut self) {
        self.shield_turn += 1;
        let turn = self.shield_turn;
        let dir = self.shield_dir();
        let mut soft = shield::Config::from_settings(vec![]);
        soft.plain = self.shield_plain;
        let mut ext = soft.clone();
        ext.on &= !self.ublock_blocks();
        let mine = l(K::SHIELD_LISTS).to_vec();
        let standard = soft.own && b(K::SHIELD_STANDARD);
        let days = i(K::SHIELD_DAYS) as u32;
        let lists = soft.on && (standard || !mine.is_empty());
        // Until the lists are in, the sites known to the program do.
        if !lists { web::BLOCKER.set(Rc::new(shield::Blocker::new(&soft))); }
        // The files are one set, which Chromium reads: one writes at a time, and none that has been overtaken.
        static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LAST.store(turn, std::sync::atomic::Ordering::SeqCst);
        let overtaken = move || LAST.load(std::sync::atomic::Ordering::SeqCst) != turn;
        std::thread::spawn(move || {
            let send = move |blocker, changed| post_remote(move |a| a.shield_written(turn, blocker, changed));
            if !lists {
                let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
                if overtaken() { return; }
                let _ = std::fs::remove_file(shield::kept());
                return send(shield::Blocker::new(&soft), shield::write(&dir, &ext).unwrap_or(false));
            }
            let build = || {
                let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
                if overtaken() { return; }
                let stamp = shield::stamp(&mine, standard, &ext);
                if shield::written(&dir) { if let Some(b) = shield::Blocker::load(&shield::kept(), &stamp, &soft) { return send(b, false); } }
                let job = shield::Job { mine: mine.clone(), standard, soft: soft.clone(), ext: ext.clone(), stamp: stamp.clone() };
                let changed = job.send().or_else(|_| job.run()).unwrap_or(false);
                send(shield::Blocker::load(&shield::kept(), &stamp, &soft).unwrap_or_else(|| shield::Blocker::new(&soft)), changed)
            };
            if standard { if let Ok(exe) = std::env::current_exe() { shield::seed(&exe.with_file_name("extensions").join(crate::ubo::ORIGINAL.file)) } }
            let had = shield::any_lists(&mine, standard);
            if had { build() }
            if shield::refresh(&mine, standard, days) || !had { build() }
        });
    }
    fn shield_written(&mut self, turn: u32, blocker: shield::Blocker, changed: bool) {
        trace!("rules {turn} of {}, changed {changed}", self.shield_turn);
        if turn != self.shield_turn { self.shield_stale |= changed; return; }
        web::BLOCKER.set(Rc::new(blocker));
        self.shield_ready = true;
        let changed = std::mem::take(&mut self.shield_stale) | changed;
        let early = std::mem::take(&mut self.early);
        if changed || shield::needed(&shield::Config::from_settings(vec![])) == self.state.shielded.is_empty() {
            self.state.shielded.clear();
            self.save_state();
            let mut seen = HashSet::new();
            let live: Vec<u32> = self.tabs.values().filter(|t| t.view.as_ref().is_some_and(|v| !v.soft)).map(|t| t.id).filter(|t| !early.contains(t)).collect();
            for t in live {
                let p = self.profile_of(t);
                if !seen.insert(p.clone()) { continue; }
                // What is going in now may be what was there before.
                if self.waiting.contains_key(&p) { self.shield_again.insert(p); } else { self.waiting.insert(p.clone(), vec![]); self.install_shield(t, p) }
            }
        }
        for t in early { if self.view(t).is_some() { self.guard(t) } }
    }

    // ---- tabs

    pub fn add(&mut self, h: isize, url: &str, private: bool, after: Option<u32>) -> u32 {
        let id = self.next;
        self.next += 1;
        let space = after.and_then(|t| self.tabs.get(&t)).map(|t| t.space).or(self.win(h).map(|w| w.space)).unwrap_or(1);
        self.tabs.insert(id, Tab { id, win: h, space, url: url.into(), title: String::new(), name: String::new(), pinned: false, private, view: None, making: false, alerts: false,
            loading: 0, sound: false, muted: false, seen: now(), opener: after, scroll: None, past: vec![], typed: false, by_hand: false, upgraded: None, picking: false,
            newwin: None, crashed: false, zoom_set: 0.0 });
        if let Some(w) = self.win_mut(h) {
            match after.and_then(|t| w.order.iter().position(|x| *x == t)) { Some(p) => w.order.insert(p + 1, id), None => w.order.push(id) }
        }
        self.dirty();
        id
    }
    /// Opens an address from a page: after it or at the end, in front or behind.
    pub fn open_from(&mut self, from: u32, url: &str, front: bool) -> u32 {
        let from = self.preview_parent(from).unwrap_or(from);
        let Some((h, private, space)) = self.tabs.get(&from).map(|t| (t.win, t.private, t.space)) else { return self.open_in_front(url) };
        // Several opened in a row keep their order.
        let after = if is(K::LINK_AT, "after") {
            let row = self.tabs_of(h);
            let at = row.iter().position(|t| *t == from).unwrap_or(0);
            Some(row[at..].iter().skip(1).take_while(|t| self.tabs[t].opener == Some(from)).last().copied().unwrap_or(from))
        } else { None };
        let id = self.add(h, url, private, after);
        // In the opener's profile, also when that isn't the one the window shows.
        if let Some(t) = self.tabs.get_mut(&id) { t.opener = Some(from); t.space = space; }
        if front { self.activate(id) } else {
            if !b(K::LAZY_LINKS) { self.ensure(id); }
            self.repaint(h);
        }
        id
    }
    pub fn open_in_front(&mut self, url: &str) -> u32 {
        let h = match self.wins.iter().filter(|w| !w.popup).max_by_key(|w| w.used).map(|w| w.id) { Some(h) => h, None => win::create(self, None, false, false) };
        // A blank tab in front is used up rather than left behind.
        if let Some(t) = self.active(h).filter(|t| self.tabs.get(t).is_some_and(|t| t.url.is_empty() && !t.private)) { self.go(t, url); return t; }
        let id = self.add(h, url, false, None);
        self.activate(id);
        id
    }
    pub fn open_private(&mut self, url: &str) {
        let Some(h) = self.front() else { return };
        let id = self.add(h, url, true, self.active(h));
        self.activate(id);
    }
    pub fn new_tab(&mut self, h: isize, private: bool) {
        let private = private || b(K::NEW_PRIVATE);
        let cur = self.active(h);
        let id = match cur.filter(|t| self.tabs[t].url.is_empty() && self.tabs[t].private == private) {
            Some(t) => t,
            None => self.add(h, "", private, cur.filter(|_| is(K::NEW_AT, "after"))),
        };
        if let Some(t) = self.tabs.get_mut(&id) { t.opener = cur.filter(|c| *c != id); }
        self.activate(id);
    }

    pub fn activate(&mut self, t: u32) {
        let Some(tab) = self.tabs.get(&t) else { return };
        let (h, space, blank) = (tab.win, tab.space, tab.url.is_empty());
        self.close_panel();
        self.popup_close();
        let before = self.panes(h).0;
        for p in before.iter().filter(|p| **p != t) { self.leave(*p) }
        if let Some(w) = self.win_mut(h) { w.space = space; w.active.insert(space, t); w.reveal = true; }
        let at = now();
        for p in self.panes(h).0 { if let Some(t) = self.tabs.get_mut(&p) { t.seen = at; } }
        if let Some(t) = self.tabs.get_mut(&t) { t.seen = at + 1; }
        self.wake_panes(h);
        if blank { self.open_address(true) } else if let Some(v) = self.view(t) { v.focus() } else { win::focus(h) }
        self.dirty();
    }
    /// Loads and places what the window now shows.
    pub fn wake_panes(&mut self, h: isize) {
        self.own_in_mut(h);
        for p in self.panes(h).0 { self.wake(p); self.ensure(p) }
        self.place(h);
        self.sweeping();
        self.repaint(h);
    }
    /// Notes what a page needs to come back, as it goes out of sight.
    fn leave(&mut self, t: u32) {
        if web::RECORDING.get() == t { web::RECORDING.set(0) }
        let Some(v) = self.view(t) else { return };
        if web::own(&v.url()).is_some() { return; }
        v.ask("[Math.round(scrollX),Math.round(scrollY)]", move |a, r| if let (Some(t), Ok(p)) = (a.tabs.get_mut(&t), serde_json::from_str(&r)) { t.scroll = Some(p) });
        v.ask(include_str!("../assets/scripts/typed.js"), move |a, r| if let Some(t) = a.tabs.get_mut(&t) { t.typed = r == "true" });
        v.ask("!!window.Notification&&Notification.permission=='granted'", move |a, r| if let Some(t) = a.tabs.get_mut(&t) { t.alerts = r == "true" });
        v.cdp("Page.getNavigationHistory", "{}", move |a, r| a.past(t, &r));
    }
    fn past(&mut self, t: u32, json: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return };
        let at = v["currentIndex"].as_u64().unwrap_or(0) as usize;
        let Some(list) = v["entries"].as_array() else { return };
        let urls = |e: &serde_json::Value| e["url"].as_str().map(str::to_string);
        let here: Vec<String> = list.iter().take(at).filter_map(urls).filter(|u| u.starts_with("http")).collect();
        if let Some(t) = self.tabs.get_mut(&t) {
            if here.is_empty() { return; }
            let keep = here.len().saturating_sub(20);
            t.past = here[keep..].to_vec();
        }
    }

    pub fn go(&mut self, t: u32, url: &str) {
        // A preview was of the page that goes now.
        if self.preview_parent(t).is_none() { self.drop_previews(t) }
        let url = web::real(url);
        let Some(tab) = self.tabs.get_mut(&t) else { return };
        // A script address would run as the page in front.
        if url.trim_start().to_ascii_lowercase().starts_with("javascript:") { return; }
        let was = std::mem::replace(&mut tab.url, url.clone());
        (tab.crashed, tab.upgraded) = (false, None);
        if was != url { tab.scroll = None; }
        tab.loading = 10;
        let h = tab.win;
        // One that hasn't begun goes here by itself when it does.
        match &tab.view { Some(v) if !v.begun && tab.newwin.is_none() => {} Some(v) => { if !v.go(&url) { tab.loading = 0; } } None => self.ensure(t) }
        self.place(h);
        if self.current() == Some(t) { if let Some(v) = self.view(t) { v.focus() } }
        self.repaint(h);
    }

    pub fn close_tab(&mut self, t: u32) {
        if self.preview_parent(t).is_some() { return self.preview_close(t); }
        self.drop_previews(t);
        let Some(tab) = self.tabs.get(&t) else { return };
        let h = tab.win;
        if self.active(h) == Some(t) && self.panel.as_ref().is_some_and(|p| p.win == h) { self.close_panel(); }
        let Some(tab) = self.tabs.get(&t) else { return };
        if !tab.private && !tab.url.is_empty() && i(K::UNDO_KEEP) > 0 {
            let k = Kept { url: tab.url.clone(), title: tab.title.clone(), name: tab.name.clone(), pinned: tab.pinned, space: tab.space, past: tab.past.clone(), seen: tab.seen };
            self.closed.push_back(k);
            while self.closed.len() > i(K::UNDO_KEEP) as usize { self.closed.pop_front(); }
        }
        let row = self.tabs_of(h);
        let next = if self.active(h) == Some(t) {
            let pane = self.panes(h).0.into_iter().find(|p| *p != t);
            let at = row.iter().position(|x| *x == t).unwrap_or(0);
            let beside = row.get(at + 1).or_else(|| at.checked_sub(1).and_then(|p| row.get(p))).copied();
            let last = row.iter().filter(|x| **x != t).max_by_key(|x| self.tabs[x].seen).copied();
            pane.or(if is(K::CLOSE_TO, "previous") { last } else { beside })
        } else { None };
        let was_active = self.active(h) == Some(t);
        self.forget(t);
        if was_active {
            match next {
                Some(n) => self.activate(n),
                None => {
                    let empty = self.win(h).is_some_and(|w| w.order.is_empty());
                    let blank = row.len() == 1 && self.closed.back().is_none();
                    if self.win(h).is_some_and(|w| w.popup) || (empty && (is(K::LAST_CLOSE, "window") || blank)) { win::close(h) } else { self.new_tab(h, false) }
                }
            }
        } else { self.wake_panes(h) }
        self.dirty();
    }
    /// Drops a tab and its page, and nothing else.
    pub fn forget(&mut self, t: u32) {
        if self.previews.iter().any(|p| p.parent == t) { self.drop_previews(t); }
        if self.find.as_ref().is_some_and(|f| f.0 == t) { self.find = None; }
        if self.popup.as_ref().is_some_and(|p| p.opener == t) { self.popup_close() }
        let Some(mut tab) = self.tabs.remove(&t) else { return };
        if let Some((_, d)) = tab.newwin.take() { unsafe { let _ = d.Complete(); } }
        if let Some(v) = tab.view.take() { v.close() }
        for w in &mut self.wins { w.drop_tab(t) }
    }
    pub fn close_window(&mut self, h: isize) {
        self.close_panel();
        let last = self.wins.iter().filter(|w| !w.popup).count() <= 1 && self.win(h).is_some_and(|w| !w.popup);
        if last { return self.quit() }
        self.save_session();
        for t in self.win(h).map(|w| w.order.clone()).unwrap_or_default() {
            if let Some(tab) = self.tabs.get(&t).filter(|t| !t.private && !t.url.is_empty()) {
                self.closed.push_back(Kept { url: tab.url.clone(), title: tab.title.clone(), name: tab.name.clone(), pinned: tab.pinned, space: tab.space, past: vec![], seen: tab.seen });
            }
            self.forget(t);
        }
        self.wins.retain(|w| w.id != h);
        win::destroy(h);
        self.dirty();
    }
    fn reopen(&mut self) {
        let Some(h) = self.front() else { return };
        // The last one of this profile: another's would open in that one, and take the window there.
        let here = self.key_in(h);
        let Some(k) = self.closed.iter().rposition(|k| self.space_key(k.space) == here).and_then(|n| self.closed.remove(n)) else { return };
        let id = self.restore(h, k);
        self.activate(id);
    }
    fn restore(&mut self, h: isize, k: Kept) -> u32 {
        let id = self.add(h, &web::real(&address::moved(&k.url)), false, None);
        let known = self.spaces.iter().any(|s| s.id == k.space);
        if let Some(t) = self.tabs.get_mut(&id) {
            t.title = k.title; t.name = k.name; t.pinned = k.pinned; t.past = k.past.iter().map(|u| address::moved(u)).collect(); t.seen = k.seen;
            if known { t.space = k.space }
        }
        id
    }
    pub fn move_tab(&mut self, t: u32, h: isize, before: Option<u32>) {
        let Some(from) = self.tabs.get(&t).map(|t| t.win) else { return };
        if from != h {
            self.drop_previews(t);
            let next = self.tabs_of(from).into_iter().filter(|x| *x != t).max_by_key(|x| self.tabs[x].seen);
            let was = self.active(from) == Some(t);
            if let Some(w) = self.win_mut(from) { w.drop_tab(t) }
            let space = self.win(h).map(|w| w.space).unwrap_or(1);
            let was_in = self.profile_of(t);
            if let Some(tab) = self.tabs.get_mut(&t) {
                tab.win = h;
                tab.space = space;
            }
            // A page keeps the sign-ins it was made with: in another profile it is made again.
            let stays = self.profile_of(t) == was_in;
            if let Some(tab) = self.tabs.get_mut(&t) {
                if stays { if let Some(v) = &tab.view { v.move_to(HWND(h as *mut _)) } } else if let Some(v) = tab.view.take() { v.close() }
            }
            if self.win(from).is_some_and(|w| w.order.is_empty()) { win::close(from) }
            else if was { match next { Some(n) => self.activate(n), None => self.new_tab(from, false) } }
        }
        if let Some(w) = self.win_mut(h) {
            w.order.retain(|x| *x != t);
            let at = before.and_then(|b| w.order.iter().position(|x| *x == b)).unwrap_or(w.order.len());
            w.order.insert(at, t);
        }
        self.repaint(h);
        self.dirty();
    }
    pub fn to_window(&mut self, t: u32, at: Option<(i32, i32)>) {
        if self.tabs.get(&t).is_none_or(|t| self.win(t.win).is_none_or(|w| w.order.len() < 2)) { return; }
        let h = win::create(self, at.map(|(x, y)| [x - 100, y - 16, 1100, 760]), false, false);
        self.move_tab(t, h, None);
        self.activate(t);
    }
    fn step(&mut self, by: isize) {
        let Some(h) = self.front() else { return };
        let (row, cur) = (self.tabs_of(h), self.active(h));
        if row.len() < 2 { return; }
        let at = row.iter().position(|t| Some(*t) == cur).unwrap_or(0) as isize;
        self.activate(row[(at + by).rem_euclid(row.len() as isize) as usize]);
    }
    pub fn jump(&mut self, n: usize) {
        let Some(h) = self.front() else { return };
        let row = self.tabs_of(h);
        // 9 is the last one, as everywhere else.
        if let Some(t) = if n == 8 { row.last() } else { row.get(n) } { self.activate(*t) }
    }
    /// Ctrl+Tab: walks the tabs by when they were last used, settling when Ctrl comes up.
    fn cycle(&mut self, by: isize) {
        if !b(K::MRU) { return self.step(by) }
        let Some(h) = self.front() else { return };
        if self.cycle.as_ref().is_none_or(|c| c.0 != h) {
            let mut row = self.tabs_of(h);
            row.sort_by_key(|t| (Some(*t) != self.active(h), std::cmp::Reverse(self.tabs[t].seen)));
            if row.len() < 2 { return; }
            self.cycle = Some((h, row, 0));
            unsafe { SetTimer(Some(hub()), T_CYCLE, 30, None); }
        }
        if let Some((_, row, at)) = &mut self.cycle { *at = (*at as isize + by).rem_euclid(row.len() as isize) as usize; }
        self.repaint(h);
    }
    pub fn cycling(&self, h: isize) -> Option<u32> { self.cycle.as_ref().filter(|c| c.0 == h).map(|c| c.1[c.2]) }
    pub fn cycle_done(&mut self) { if let Some((_, row, at)) = self.cycle.take() { if self.tabs.contains_key(&row[at]) { self.activate(row[at]) } } }

    // ---- split view

    pub fn split_with(&mut self, t: u32, url: &str) {
        let Some((h, private)) = self.tabs.get(&t).map(|t| (t.win, t.private)) else { return };
        let id = self.add(h, url, private, Some(t));
        self.join(t, id);
    }
    pub fn join(&mut self, t: u32, other: u32) {
        if t == other || self.tabs.get(&t).map(|t| (t.win, t.space)) != self.tabs.get(&other).map(|t| (t.win, t.space)) { return; }
        let Some(h) = self.tabs.get(&t).map(|t| t.win) else { return };
        if let Some(w) = self.win_mut(h) {
            w.unsplit(other);
            let at = w.splits.iter().position(|(s, _)| s.contains(&t)).unwrap_or_else(|| { w.splits.push((vec![t], vec![1.0])); w.splits.len() - 1 });
            let (s, r) = &mut w.splits[at];
            if s.len() >= 4 { return; }
            let p = s.iter().position(|x| *x == t).unwrap_or(0) + 1;
            s.insert(p, other);
            *r = vec![1.0 / s.len() as f32; s.len()];
        }
        self.activate(other);
    }
    fn focus_pane(&mut self, by: isize) {
        let Some(h) = self.front() else { return };
        let p = self.panes(h).0;
        let at = p.iter().position(|t| Some(*t) == self.active(h)).unwrap_or(0) as isize + by;
        if at >= 0 && (at as usize) < p.len() { self.activate(p[at as usize]) }
    }

    // ---- spaces

    pub fn go_space(&mut self, id: u32) {
        let Some(h) = self.front() else { return };
        if self.win(h).is_none_or(|w| w.space == id) { return; }
        self.close_panel();
        for p in self.panes(h).0 { self.leave(p) }
        if let Some(w) = self.win_mut(h) { w.space = id; w.scroll = 0.0; }
        match self.active(h).filter(|t| self.tabs.contains_key(t)).or_else(|| self.tabs_of(h).first().copied()) {
            Some(t) => self.activate(t),
            None => self.new_tab(h, false),
        }
    }
    fn step_space(&mut self, by: isize) {
        let Some(at) = self.front().and_then(|h| self.win(h)).and_then(|w| self.spaces.iter().position(|s| s.id == w.space)) else { return };
        let id = self.spaces[(at as isize + by).rem_euclid(self.spaces.len() as isize) as usize].id;
        self.go_space(id);
    }
    pub fn delete_space(&mut self, id: u32) {
        if self.spaces.len() < 2 { return; }
        let to = self.spaces.iter().find(|s| s.id != id).map(|s| s.id).unwrap_or(1);
        self.close_panel();
        for t in self.tabs.values().filter(|t| t.space == id).map(|t| t.id).collect::<Vec<_>>() { self.forget(t) }
        self.spaces.retain(|s| s.id != id);
        for h in self.wins.iter().filter(|w| w.space == id).map(|w| w.id).collect::<Vec<_>>() {
            if let Some(w) = self.win_mut(h) { w.space = to; w.active.remove(&id); }
            match self.active(h).or_else(|| self.tabs_of(h).first().copied()) { Some(t) => self.activate(t), None => self.new_tab(h, false) }
        }
        self.dirty();
    }

    // ---- what pages say

    pub fn upgraded(&mut self, t: u32, plain: String, up: String) {
        self.go(t, &up);
        if let Some(tab) = self.tabs.get_mut(&t) { tab.upgraded = Some((plain, 0)); }
    }
    pub fn nav_started(&mut self, t: u32, id: u64, url: String) {
        let Some(tab) = self.tabs.get_mut(&t) else { return };
        tab.loading = 30;
        if web::RECORDING.get() == t { web::RECORDING.set(0) }
        tab.picking = false;
        tab.upgraded = tab.upgraded.take().filter(|(p, _)| address::host(p) == address::host(&url)).map(|(p, _)| (p, id));
        let dark = self.sites.for_url(&url).and_then(|s| s.dark).unwrap_or(b(K::DARKEN));
        if let Some(v) = self.view(t) {
            // JavaScript off everywhere still leaves our own pages working.
            if !b(K::JS) { unsafe { if let Ok(s) = v.web.Settings() { let _ = s.SetIsScriptEnabled(web::own(&url).is_some()); } } }
            v.cdp("Emulation.setAutoDarkModeOverride", if dark { r#"{"enabled":true}"# } else { "{}" }, |_, _| {});
        }
        self.repaint_tab(t);
    }
    pub fn nav_step(&mut self, t: u32, at: u8) {
        if let Some(tab) = self.tabs.get_mut(&t) { if tab.loading > 0 { tab.loading = at.max(tab.loading) } }
        if at == 60 { self.zoom_for(t) }
        self.repaint_tab(t);
    }
    pub fn nav_done(&mut self, t: u32, id: u64, ok: bool, why: COREWEBVIEW2_WEB_ERROR_STATUS) {
        let Some(tab) = self.tabs.get_mut(&t) else { return };
        tab.loading = 0;
        // The page before and the http address given up end at about the same time, and say nothing of this.
        let ours = tab.upgraded.as_ref().is_some_and(|x| x.1 == id);
        let retry = if ours { tab.upgraded.take().map(|x| x.0).filter(|_| !ok && why != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED) } else { None };
        if let Some(plain) = retry {
            if let Some(x) = address::host(&plain) { web::PLAIN.with_borrow_mut(|p| p.insert(x.to_string())); }
            return self.go(t, &plain);
        }
        if ok {
            tab.crashed = false;
            let typed = std::mem::take(&mut tab.by_hand);
            if let Some((x, y)) = tab.scroll.take().filter(|p| *p != (0, 0)) { if let Some(v) = &tab.view { v.script(&format!("scrollTo({x},{y})")) } }
            if !tab.private && b(K::KEEP_HISTORY) && web::own(&tab.url).is_none() { let (u, n) = (tab.url.clone(), tab.title.clone()); self.own_of_mut(t).history.visit(&u, &n, typed, now()); }
        }
        self.repaint_tab(t);
        self.dirty();
    }
    pub fn source(&mut self, t: u32, url: String, same_page: bool) {
        let Some(tab) = self.tabs.get_mut(&t) else { return };
        if url == "about:blank" && !tab.url.is_empty() && tab.loading > 0 { return; }
        if tab.url != url && !same_page { tab.title.clear(); }
        tab.url = url;
        if same_page && !tab.private && b(K::KEEP_HISTORY) && tab.loading == 0 { let (u, n) = (tab.url.clone(), tab.title.clone()); self.own_of_mut(t).history.visit(&u, &n, false, now()); }
        self.repaint_tab(t);
        self.dirty();
    }
    pub fn titled(&mut self, t: u32, title: String) {
        let Some(tab) = self.tabs.get_mut(&t) else { return };
        tab.title = title.chars().filter(|c| !c.is_control()).take(300).collect();
        let (h, front, keep) = (tab.win, tab.title.clone(), (!tab.private && b(K::KEEP_HISTORY)).then(|| tab.url.clone()));
        if let Some(u) = keep { self.own_of_mut(t).history.set_title(&u, &front); }
        if self.active(h) == Some(t) { win::title(h, &front) }
        self.repaint(h);
        self.dirty();
    }
    pub fn touch_bar(&mut self, t: u32) { self.repaint_tab(t) }
    pub fn favicon(&mut self, t: u32, png: Vec<u8>) {
        let Some(tab) = self.tabs.get(&t) else { return };
        let (Some(site), private) = (address::site(&tab.url), tab.private) else { return };
        if png.is_empty() || web::own(&tab.url).is_some() { return; }
        let icon = draw::Bitmap::decode(&png, 32).map(Rc::new);
        if icon.is_none() { return; }
        if !private { store::write(&icon_file(&site), png); }
        self.icons.insert(site, icon);
        self.repaint_tab(t);
    }
    /// The site's icon, from memory or disk.
    pub fn icon(&mut self, url: &str) -> Option<Rc<draw::Bitmap>> {
        let site = address::site(url)?;
        if let Some(i) = self.icons.get(&site) { return i.clone(); }
        if self.icons.len() > 300 { self.icons.clear(); }
        let icon = store::read(&icon_file(&site)).and_then(|x| draw::Bitmap::decode(&x, 32)).map(Rc::new);
        self.icons.insert(site, icon.clone());
        icon
    }
    pub fn sounding(&mut self, t: u32, on: bool) { if let Some(tab) = self.tabs.get_mut(&t) { tab.sound = on; tab.seen = tab.seen.max(now()); } self.repaint_tab(t) }
    pub fn focused(&mut self, t: u32) {
        let Some(h) = self.tabs.get(&t).map(|t| t.win) else { return };
        if self.active(h) != Some(t) && self.panes(h).0.contains(&t) {
            if let Some(w) = self.win_mut(h) { let s = w.space; w.active.insert(s, t); }
            self.repaint(h);
        }
        if self.panel.as_ref().is_some_and(|p| p.mode != Mode::Find) { self.close_panel() }
    }
    pub fn escape(&mut self, t: u32) {
        let Some(h) = self.tabs.get(&t).map(|t| t.win) else { return };
        if self.panel.is_some() { self.close_panel() } else if self.preview_parent(t).is_some() || self.over(t) != t { self.preview_close(t) } else if self.tabs[&t].loading > 0 { if let Some(v) = self.view(t) { unsafe { let _ = v.web.Stop(); } } } else { self.repaint(h) }
    }
    pub fn page_full(&mut self, t: u32, on: bool) {
        let Some(h) = self.tabs.get(&t).map(|t| t.win) else { return };
        if let Some(w) = self.win_mut(h) { w.page_full = on.then_some(t); }
        win::fullscreen(self, h);
    }
    pub fn new_window(&mut self, from: u32, url: String, size: Option<(u32, u32)>, behind: bool, nw: NewWindow) {
        let Some(tab) = self.tabs.get(&from) else { unsafe { let _ = nw.1.Complete(); } return };
        let private = tab.private;
        if let Some((w, hh)) = size.filter(|_| b(K::POPUPS_SMALL)) {
            let space = tab.space;
            let h = win::create(self, Some([i32::MIN, 0, (w as i32).clamp(320, 1600), (hh as i32).clamp(240, 1200)]), true, false);
            if let Some(w) = self.win_mut(h) { w.space = space; }
            let id = self.add(h, &url, private, None);
            if let Some(t) = self.tabs.get_mut(&id) { t.newwin = Some(nw); t.space = space; }
            return self.activate(id);
        }
        let front = b(K::LINK_FRONT) && !behind;
        if !front && b(K::LAZY_LINKS) {
            unsafe { let _ = nw.0.SetHandled(true); let _ = nw.1.Complete(); }
            self.open_from(from, &url, false);
            return;
        }
        let url = if url.is_empty() { "about:blank".to_string() } else { url };
        // Held back until it carries the opener's window, or it would load on its own first.
        let id = self.open_from_held(from, &url, nw);
        if front { self.activate(id) } else { self.ensure(id); self.repaint_tab(id) }
    }
    fn open_from_held(&mut self, from: u32, url: &str, nw: NewWindow) -> u32 {
        let lazy = settings::get(K::LAZY_LINKS);
        settings::put(K::LAZY_LINKS, settings::Val::B(true));
        let id = self.open_from(from, url, false);
        settings::put(K::LAZY_LINKS, lazy);
        if let Some(t) = self.tabs.get_mut(&id) { t.newwin = Some(nw); }
        id
    }
    pub fn picker_said(&mut self, t: u32, json: &str) {
        if json.starts_with("{\"preview\"") && json.len() < 70_000 {
            // Only for someone at the keyboard or mouse, whatever the page says.
            let mut l = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
            let fresh = unsafe { GetLastInputInfo(&mut l).as_bool() && windows::Win32::System::SystemInformation::GetTickCount().wrapping_sub(l.dwTime) < 3000 };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return };
            let n = |k: &str| v[k].as_f64().unwrap_or(0.0).clamp(0.0, 32000.0) as f32;
            if fresh && !is(K::PREVIEW, "off") || self.tabs.get(&t).is_some_and(|t| t.pinned) && fresh { self.preview(t, v["preview"].as_str().unwrap_or(""), n("x"), n("y")) }
            return;
        }
        let Some(tab) = self.tabs.get_mut(&t).filter(|t| t.picking) else { return };
        let Some(site) = address::site(&tab.url) else { return };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return };
        let sel = v["selector"].as_str().unwrap_or("").to_string();
        match v["picker"].as_str() {
            Some("hide") if !sel.is_empty() && sel.len() < 2000 => self.sites.edit(&site, |s| if s.hide.len() < 500 && !s.hide.contains(&sel) { s.hide.push(sel) }),
            Some("undo") => self.sites.edit(&site, |s| s.hide.retain(|x| *x != sel)),
            Some("end") => { tab.picking = false; return }
            _ => return,
        }
        self.renew_scripts();
    }
    /// Site changes, put into every open page's start again.
    pub fn renew_scripts(&mut self) {
        let js = self.sites.scripts();
        let shield = shield::script(&shield::Config::from_settings(vec![]));
        for t in self.tabs.values_mut() {
            let id = t.id;
            let Some(v) = &mut t.view else { continue };
            v.clear_scripts();
            v.filter();
            if v.soft { if let Some(js) = &shield { v.at_start(id, js) } }
            for js in &js { v.at_start(id, js) }
            if let Some(js) = crate::preview::script(t.pinned) { v.at_start(id, &js) }
            if b(K::LITE) { v.at_start(id, crate::preview::MEMORY) }
        }
    }

    // ---- zoom

    fn zoom_for(&mut self, t: u32) {
        let Some(tab) = self.tabs.get(&t) else { return };
        let own = self.sites.for_url(&tab.url).and_then(|s| s.zoom).filter(|_| b(K::ZOOM_SITE)).map(|z| z as i64);
        self.set_zoom(t, own.unwrap_or(i(K::ZOOM)) as f64 / 100.0, false);
    }
    fn set_zoom(&mut self, t: u32, z: f64, keep: bool) {
        let z = z.clamp(0.25, 5.0);
        let Some(tab) = self.tabs.get_mut(&t) else { return };
        tab.zoom_set = z;
        if let Some(v) = &tab.view { unsafe { let mut was = 0.0; let _ = v.ctl.ZoomFactor(&mut was); if (was - z).abs() > 0.001 { let _ = v.ctl.SetZoomFactor(z); } } }
        if keep { self.keep_zoom(t, z) }
    }
    pub fn zoomed(&mut self, t: u32, z: f64) {
        // Ours come back too; only the wheel's are news.
        if self.tabs.get(&t).is_some_and(|t| t.zoom_set > 0.0 && (t.zoom_set - z).abs() > 0.001 && t.loading == 0) {
            if let Some(t) = self.tabs.get_mut(&t) { t.zoom_set = z }
            self.keep_zoom(t, z);
        }
    }
    fn keep_zoom(&mut self, t: u32, z: f64) {
        let Some(tab) = self.tabs.get(&t).filter(|t| !t.private && b(K::ZOOM_SITE)) else { return };
        let Some(site) = address::site(&tab.url) else { return };
        let pct = (z * 100.0).round() as u16;
        self.sites.edit(&site, |s| s.zoom = (pct as i64 != i(K::ZOOM)).then_some(pct));
    }

    // ---- memory

    /// The sweep only ticks while there is a hidden page to look at.
    pub fn sweeping(&self) {
        let any = i(K::AUTOCLOSE) > 0 || self.tabs.values().any(|t| t.view.as_ref().is_some_and(|v| !v.shown));
        unsafe { if any { SetCoalescableTimer(Some(hub()), T_SWEEP, 20_000, None, 5_000); } else { let _ = KillTimer(Some(hub()), T_SWEEP); } }
    }
    pub fn sweep(&mut self) {
        let at = now();
        self.tend();
        if i(K::AUTOCLOSE) > 0 {
            let old: Vec<u32> = self.tabs.values().filter(|t| !t.pinned && !self.shown(t.id) && at.saturating_sub(t.seen) > i(K::AUTOCLOSE) as u64 * 86400).map(|t| t.id).collect();
            for t in old { self.close_tab(t) }
        }
        self.sweeping();
    }
    pub fn sleep(&mut self, t: u32) {
        if self.shown(t) { return; }
        if self.preview_parent(t).is_some() { return self.drop_previews(t); }
        self.drop_previews(t);
        if self.find.as_ref().is_some_and(|f| f.0 == t) { self.find = None; }
        if let Some(tab) = self.tabs.get_mut(&t) { if let Some(v) = tab.view.take() { v.close() } tab.loading = 0; tab.sound = false; }
        self.repaint_tab(t);
    }

    // ---- the panel

    pub fn close_panel(&mut self) {
        if let Some(p) = self.panel.take() {
            if p.mode == Mode::Find { if let Some((_, f)) = self.find.take() { unsafe { let _ = f.Stop(); } } }
            panel::close();
            self.repaint(p.win);
        }
    }
    fn show_panel(&mut self, mode: Mode, text: &str, hint: &str, ask: Option<Ask>, new_tab: bool) {
        let Some(h) = self.front() else { return };
        let tab = self.active(h).unwrap_or(0);
        self.close_panel();
        let at = win::panel_rect(self, h, mode);
        self.panel = Some(Panel { win: h, mode, tab, rows: vec![], ask, typed: text.into(), suggestions: vec![], new_tab });
        panel::set_palette(self.tabs.get(&tab).filter(|t| t.private).map(|_| draw::Palette::private()));
        panel::open(&panel::Open { owner: HWND(h as *mut _), at, dpi: win::dpi(h), mode, text, select_all: true, hint });
        self.repaint(h);
    }
    /// The floating field stays over its window when that moves or changes size.
    pub fn panel_follow(&mut self, h: isize) {
        if let Some(p) = self.panel.as_ref().filter(|p| p.win == h) { panel::place(win::panel_rect(self, h, p.mode), win::dpi(h)) }
    }
    pub fn open_address(&mut self, blank: bool) {
        let url = self.current().and_then(|t| self.tabs.get(&t)).map(|t| App::shown_url(&t.url)).unwrap_or_default();
        self.show_panel(Mode::Address, if blank { "" } else { &url }, "Search or type an address", None, false);
        if blank { self.fill("") }
    }
    fn ask(&mut self, ask: Ask, text: &str, hint: &str) { self.show_panel(Mode::Prompt, text, hint, Some(ask), false) }

    fn recent(&self, h: isize) -> Vec<u32> {
        // Of the profile in front only, and nothing private unless that is where it is asked from.
        let (here, private) = (self.key_in(h), self.active(h).and_then(|t| self.tabs.get(&t)).is_some_and(|t| t.private));
        let mut row: Vec<u32> = self.tabs.values().filter(|t| t.win == h && !t.url.is_empty() && (private || !t.private) && self.space_key(t.space) == here).map(|t| t.id).collect();
        row.sort_by_key(|t| std::cmp::Reverse(self.tabs[t].seen));
        row
    }
    fn fill(&mut self, typed: &str) {
        let Some(p) = &self.panel else { return };
        let (h, mode, tab) = (p.win, p.mode, p.tab);
        let labels: Vec<(u32, String, String)> = self.recent(h).iter().map(|t| { let t = &self.tabs[t]; (t.id, self.label(t), App::shown_url(&t.url)) }).filter(|t| mode == Mode::Switch || t.0 != tab).collect();
        let open: Vec<OpenTab> = labels.iter().map(|(id, t, u)| OpenTab { id: *id, title: t, url: u }).collect();
        let rows = match mode {
            Mode::Switch => omnibox::switcher(typed, &open, true),
            Mode::Address => { let o = self.own_of(tab); omnibox::rows_for(typed, panel::text() != typed, &o.history, &o.bookmarks, &open, &p.suggestions) }
            _ => return,
        };
        let items = rows.iter().map(|r| panel::Item {
            title: r.title.clone(), detail: r.detail.clone(),
            right: match r.kind { RowKind::Command(c) => crate::keys::key_of(c).map(|k| k.to_string()).unwrap_or_default(), RowKind::Tab(_) if mode == Mode::Address => "Switch to tab".into(), _ => String::new() },
            icon: Some(match r.kind {
                RowKind::Search | RowKind::Suggestion => draw::Icon::Search, RowKind::Bookmark => draw::Icon::BookmarkFilled, RowKind::History => draw::Icon::History,
                RowKind::Tab(_) => draw::Icon::Tab, RowKind::Command(_) => draw::Icon::Settings, RowKind::Go => draw::Icon::Forward }),
        }).collect();
        if let Some(p) = &mut self.panel { p.rows = rows; }
        panel::set_items(items, if mode == Mode::Switch || !typed.is_empty() { Some(0) } else { None });
    }
    pub fn panel_event(&mut self, e: panel::Event) {
        let Some(p) = &mut self.panel else { return };
        match e {
            panel::Event::Changed(text) => {
                p.typed = text.clone();
                p.suggestions.clear();
                match p.mode {
                    Mode::Find => return self.find_start(text),
                    Mode::Prompt => return,
                    _ => {}
                }
                let (address, tab) = (p.mode == Mode::Address, p.tab);
                if address && b(K::S_INLINE) { let o = self.own_of(tab); if let Some(c) = omnibox::complete(&text, &o.history, &o.bookmarks) { panel::set_complete(&c) } }
                self.fill(&text);
                if !address { return; }
                unsafe {
                    if b(K::SUGGEST) && address::sendable(&text) && self.tabs.get(&tab).is_some_and(|t| !t.private) { SetTimer(Some(hub()), T_SUGGEST, i(K::SUGGEST_MS).max(10) as u32, None); }
                    else { let _ = KillTimer(Some(hub()), T_SUGGEST); }
                }
            }
            panel::Event::Enter { shift, alt, index, text, ctrl } => match p.mode {
                Mode::Find => self.find_step(!shift),
                Mode::Prompt => { let ask = p.ask.take(); self.close_panel(); self.answer(ask, text) }
                _ => {
                    let row = index.filter(|i| *i > 0 || p.mode == Mode::Switch).and_then(|i| p.rows.get(i)).cloned();
                    let new = p.new_tab || alt || ctrl;
                    // Shift searches for what was typed, not for what was offered.
                    let text = if shift { p.typed.clone() } else { text };
                    self.choose(row, text, shift, new)
                }
            },
            panel::Event::Click(n, ctrl) => { let row = p.rows.get(n).cloned(); let t = p.typed.clone(); self.choose(row, t, false, ctrl) }
            panel::Event::Move(_) => {}
            panel::Event::Closed => {
                let (h, mode) = (p.win, p.mode);
                self.panel = None;
                if mode == Mode::Find { if let Some((_, f)) = self.find.take() { unsafe { let _ = f.Stop(); } } }
                if self.front() == Some(h) { if let Some(v) = self.active(h).and_then(|t| self.view(t)) { v.focus() } }
                self.repaint(h);
            }
        }
    }
    fn choose(&mut self, row: Option<Row>, text: String, shift: bool, new: bool) {
        let Some(p) = &self.panel else { return };
        let (tab, switch) = (p.tab, p.mode == Mode::Switch);
        let url = match row.as_ref().map(|r| (&r.kind, &r.url)) {
            Some((RowKind::Tab(t), _)) => { let t = *t; self.close_panel(); return self.activate(t) }
            Some((RowKind::Command(c), _)) => { let c = *c; self.close_panel(); return self.run(c) }
            Some((_, url)) if !url.is_empty() => url.clone(),
            _ if text.trim().is_empty() || switch => return,
            _ => address::resolve(&text, shift),
        };
        self.close_panel();
        if new { let t = self.open_from(tab, &url, true); if let Some(t) = self.tabs.get_mut(&t) { t.by_hand = true } return; }
        if let Some(t) = self.tabs.get_mut(&tab) { t.by_hand = true }
        self.go(tab, &url);
    }
    pub fn suggest(&mut self) {
        unsafe { let _ = KillTimer(Some(hub()), T_SUGGEST); }
        let Some(p) = self.panel.as_ref().filter(|p| p.mode == Mode::Address) else { return };
        let words = p.typed.clone();
        let Some(url) = address::suggest_url(&words) else { return };
        crate::net::get_async(url, 256 << 10, 1500, move |r| {
            let Ok(bytes) = r else { return };
            let got = address::parse_suggestions(&bytes, &words);
            post_remote(move |a| {
                if let Some(p) = a.panel.as_mut().filter(|p| p.typed == words && p.mode == Mode::Address) { p.suggestions = got; a.fill(&words) }
            });
        });
    }
    fn answer(&mut self, ask: Option<Ask>, text: String) {
        let text: String = text.trim().chars().take(120).collect();
        match ask {
            Some(Ask::Rename(t)) => if let Some(t) = self.tabs.get_mut(&t) { t.name = text },
            Some(Ask::RenameSpace(id)) if !text.is_empty() => if let Some(s) = self.spaces.iter_mut().find(|s| s.id == id) { s.name = text },
            Some(Ask::NewSpace) if !text.is_empty() => {
                let id = self.spaces.iter().map(|s| s.id).max().unwrap_or(0) + 1;
                // Its own from the start. A name made from the number would come round again, and bring what was there before.
                let profile = self.fresh();
                self.spaces.push(Space { id, name: text, profile, ..Default::default() });
                self.go_space(id);
                self.save_now();
            }
            _ => {}
        }
        for w in &self.wins { win::invalidate(w.id) }
        self.dirty();
    }

    // ---- find

    fn find_start(&mut self, text: String) {
        let Some(t) = self.panel.as_ref().map(|p| p.tab) else { return };
        self.find_term = text.clone();
        let Some(v) = self.view(t) else { return };
        let native = windows::core::Interface::cast::<ICoreWebView2_28>(&v.web).ok()
            .zip(web::env().and_then(|e| windows::core::Interface::cast::<ICoreWebView2Environment15>(&e).ok()));
        let Some((w, e)) = native else { self.find = None; if text.is_empty() { panel::set_note("") } else { self.find_step(true) } return };
        unsafe {
            let _: windows::core::Result<()> = (|| {
                let f = w.Find()?;
                if text.is_empty() { panel::set_note(""); self.find = None; return f.Stop(); }
                let o = e.CreateFindOptions()?;
                o.SetFindTerm(&web::h(&text))?;
                o.SetShouldHighlightAllMatches(true)?;
                o.SetSuppressDefaultFindDialog(true)?;
                let mut token = 0;
                if self.find.as_ref().is_none_or(|x| x.0 != t) {
                    f.add_MatchCountChanged(&webview2_com::FindMatchCountChangedEventHandler::create(Box::new(|_, _| { post(App::find_note); Ok(()) })), &mut token)?;
                    f.add_ActiveMatchIndexChanged(&webview2_com::FindActiveMatchIndexChangedEventHandler::create(Box::new(|_, _| { post(App::find_note); Ok(()) })), &mut token)?;
                }
                f.Start(&o, &webview2_com::FindStartCompletedHandler::create(Box::new(|_| { post(App::find_note); Ok(()) })))?;
                self.find = Some((t, f));
                Ok(())
            })();
        }
    }
    fn find_note(&mut self) {
        let Some((_, f)) = &self.find else { return };
        let (mut n, mut at) = (0, 0);
        unsafe { let _ = f.MatchCount(&mut n); let _ = f.ActiveMatchIndex(&mut at); }
        if self.panel.as_ref().is_some_and(|p| p.mode == Mode::Find) { panel::set_note(&if n > 0 { format!("{}/{n}", at.max(0)) } else { "None".into() }) }
    }
    fn find_step(&mut self, forward: bool) {
        if let Some((_, f)) = &self.find { unsafe { let _ = if forward { f.FindNext() } else { f.FindPrevious() }; } return; }
        if self.find_term.is_empty() { return; }
        let js = format!("window.find({},false,{},true)", serde_json::json!(self.find_term), !forward);
        if let Some(v) = self.current().and_then(|t| self.view(t)) { v.ask(&js, |a, r| if a.panel.as_ref().is_some_and(|p| p.mode == Mode::Find) { panel::set_note(if r == "true" { "" } else { "None" }) }) }
    }

    // ---- commands

    pub fn internal(&mut self, name: &str) {
        let url = format!("{}{name}", web::origin());
        // One of another profile shows that profile's bookmarks, and going to it would leave this one.
        let here = self.front().map(|h| self.key_in(h)).unwrap_or_default();
        if let Some(t) = self.tabs.values().find(|t| t.url.split('#').next() == url.split('#').next() && self.space_key(t.space) == here).map(|t| t.id) {
            if name.contains('#') { self.go(t, &url) }
            return self.activate(t);
        }
        match self.current() {
            Some(t) if !self.tabs[&t].url.is_empty() || self.tabs[&t].private => { let h = self.tabs[&t].win; let id = self.add(h, &url, false, Some(t)); self.activate(id) }
            _ => { self.open_in_front(&url); }
        }
    }
    /// The bookmark bar comes with the first bookmark and goes with the last, in every window.
    pub fn marks_changed(&mut self) {
        if !self.from_page { for v in self.tabs.values().filter(|t| web::own(&t.url).is_some_and(|n| n.starts_with("bookmarks"))).filter_map(|t| t.view.as_ref()) { v.send("{\"push\":\"bookmarks\"}") } }
        for h in self.wins.iter().map(|w| w.id).collect::<Vec<_>>() { self.place(h); self.repaint(h) }
    }
    fn toggle(&mut self, k: K) { settings::put(k, settings::Val::B(!b(k))); self.save_settings(); self.changed(k) }

    pub fn run(&mut self, c: Cmd) {
        use Cmd::*;
        let Some(h) = self.front() else { return };
        // What is said to a page is said to the preview, when there is one over it.
        let t = self.active(h).map(|t| if matches!(c, CloseTab | Back | Forward | Reload | Reload2 | ReloadHard | Stop | ZoomIn | ZoomOut | ZoomReset | CopyAddress | CopyMarkdown | Print | SavePage | SavePdf | Bookmark
            | DevTools | Reader | Darken | Mute | PreviewOpen | PreviewSplit | PreviewClose) { self.over(t) } else { t });
        let web = |a: &App| t.and_then(|t| a.view(t)).map(|v| v.web.clone());
        match c {
            NewTab => self.new_tab(h, false),
            NewPrivate => self.new_tab(h, true),
            NewWindow => { let n = win::create(self, None, false, true); self.new_tab(n, false) }
            OpenAddress => self.open_address(false),
            OpenFile => later(move || if let Some(p) = win::pick(h, false, None) { post(move |a| if let Some(u) = address::url_from(&p) { a.open_in_front(&u); }) }),
            CloseTab => if let Some(t) = t { self.close_tab(t) },
            CloseWindow => win::close(h),
            PreviewOpen => if let Some(t) = t { self.preview_keep(t) },
            PreviewSplit => if let Some(t) = t { self.preview_split(t) },
            PreviewClose => if let Some(t) = t { self.preview_close(t) },
            Reopen => self.reopen(),
            Quit => self.ask_quit(),
            Print => if let Some(w) = web(self) { unsafe { match windows::core::Interface::cast::<ICoreWebView2_16>(&w) { Ok(w) => { let _ = w.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER); } Err(_) => { if let Some(v) = t.and_then(|t| self.view(t)) { v.script("print()") } } } } },
            SavePage => if let Some(Ok(w)) = web(self).map(|w| windows::core::Interface::cast::<ICoreWebView2_25>(&w)) { unsafe { let _ = w.ShowSaveAsUI(&webview2_com::ShowSaveAsUICompletedHandler::create(Box::new(|_, _| Ok(())))); } },
            SavePdf => if let Some(Ok(w)) = web(self).map(|w| windows::core::Interface::cast::<ICoreWebView2_7>(&w)) {
                let name = t.map(|t| self.label(&self.tabs[&t])).unwrap_or_default();
                later(move || if let Some(p) = win::save_as(h, &format!("{}.pdf", win::file_name(&name))) {
                    unsafe { let _ = w.PrintToPdf(&web::h(&p), None::<&ICoreWebView2PrintSettings>, &webview2_com::PrintToPdfCompletedHandler::create(Box::new(|_, _| Ok(())))); }
                });
            },
            Reload | Reload2 => if let Some(t) = t { match self.view(t) { Some(v) => unsafe { let _ = v.web.Reload(); }, None => self.ensure(t) } },
            ReloadHard => if let Some(v) = t.and_then(|t| self.view(t)) { v.cdp("Page.reload", r#"{"ignoreCache":true}"#, |_, _| {}) },
            Stop => if let Some(w) = web(self) { unsafe { let _ = w.Stop(); } },
            ToggleColumn => { if let Some(w) = self.win_mut(h) { w.folded = !w.folded; w.peek = false; } self.place(h); self.repaint(h) }
            ToggleTop => { let v = if is(K::TABS_AT, "top") { "left" } else { "top" }; settings::put(K::TABS_AT, settings::Val::S(v.into())); self.save_settings(); self.changed(K::TABS_AT) }
            ToggleBar => self.toggle(K::TOOLBAR),
            ToggleMarks => self.toggle(K::MARKS),
            OnTop => self.toggle(K::ON_TOP),
            FullScreen => { if let Some(w) = self.win_mut(h) { w.full = !w.full; } win::fullscreen(self, h) }
            Reader => if let Some(v) = t.and_then(|t| self.view(t)) {
                let o = serde_json::json!({"font": &*s(K::READER_FONT), "size": i(K::READER_SIZE), "width": i(K::READER_WIDTH), "line": i(K::READER_LINE), "dark": draw::is_dark()});
                v.script(&format!("{}({o})", script(include_str!("../assets/scripts/reader.js"))));
            },
            Float => if let Some(v) = t.and_then(|t| self.view(t)) {
                let p = serde_json::json!({"expression": include_str!("../assets/scripts/float.js"), "userGesture": true, "awaitPromise": true});
                v.cdp("Runtime.evaluate", &p.to_string(), |_, _| {});
            },
            Hide => if let Some(tab) = t.and_then(|t| self.tabs.get_mut(&t)) { if let Some(v) = &tab.view { tab.picking = true; v.script(&format!("{}()", script(include_str!("../assets/scripts/picker.js")))) } },
            Unhide => if let Some(site) = t.and_then(|t| address::site(&self.tabs[&t].url)) { self.sites.edit(&site, |s| s.hide.clear()); self.renew_scripts(); self.run(Reload) },
            Darken => if let Some(site) = t.and_then(|t| address::site(&self.tabs[&t].url)) {
                let on = !self.sites.map.get(&site).and_then(|s| s.dark).unwrap_or(b(K::DARKEN));
                self.sites.edit(&site, |s| s.dark = (on != b(K::DARKEN)).then_some(on));
                if let Some(v) = t.and_then(|t| self.view(t)) { v.cdp("Emulation.setAutoDarkModeOverride", if on { r#"{"enabled":true}"# } else { "{}" }, |_, _| {}) }
            },
            ZoomIn | ZoomOut => if let Some(t) = t { let z = self.tabs[&t].zoom_set; let z = if z > 0.0 { z } else { 1.0 }; self.set_zoom(t, zoom_step(z, c == ZoomIn), true) },
            ZoomReset => if let Some(t) = t { self.set_zoom(t, i(K::ZOOM) as f64 / 100.0, true) },
            DevTools => if let Some(w) = web(self) { unsafe { let _ = w.OpenDevToolsWindow(); } },
            TaskManager => if let Some(Ok(w)) = web(self).map(|w| windows::core::Interface::cast::<ICoreWebView2_6>(&w)) { unsafe { let _ = w.OpenTaskManagerWindow(); } },
            Back => if let Some(t) = t { self.back(t) },
            Forward => if let Some(w) = web(self) { unsafe { let _ = w.GoForward(); } },
            Home => { let u = s(K::HOMEPAGE); if let (Some(t), Some(u)) = (t, address::url_from(&u)) { self.go(t, &u) } else { self.new_tab(h, false) } }
            NextTab => self.step(1),
            PrevTab => self.step(-1),
            Recent => self.cycle(1),
            RecentBack => self.cycle(-1),
            SearchTabs => { self.show_panel(Mode::Switch, "", "Search tabs and commands", None, false); self.fill("") }
            Pin => if let Some(t) = t { self.pin(t) },
            Rename => if let Some(t) = t { self.rename(t) },
            Duplicate => if let Some(t) = t { let u = self.tabs[&t].url.clone(); if !u.is_empty() { self.open_from(t, &u, true); } },
            CopyAddress => if let Some(t) = t { win::copy(&App::shown_url(&self.tabs[&t].url)) },
            CopyMarkdown => if let Some(t) = t { let t = &self.tabs[&t]; win::copy(&format!("[{}]({})", self.label(t).replace(['[', ']'], ""), App::shown_url(&t.url))) },
            PasteGo => if let (Some(t), Some(text)) = (t, win::pasted()) { let u = address::resolve(text.trim(), false); if !text.trim().is_empty() { self.close_panel(); self.go(t, &u) } },
            Mute => if let Some(t) = t { self.mute(t) },
            Sleep => if let Some(t) = t { self.put_away(t) },
            SleepOthers => for x in self.tabs.keys().copied().collect::<Vec<_>>() { if !self.tabs[&x].private { self.sleep(x) } },
            KeepAwake => if let Some(site) = t.and_then(|t| address::site(&self.tabs[&t].url)) {
                let mut list = l(K::AWAKE).to_vec();
                if list.contains(&site) { list.retain(|x| *x != site) } else { list.push(site) }
                settings::put(K::AWAKE, settings::Val::L(list.into()));
                self.save_settings();
            },
            CloseOthers => for x in self.tabs_of(h) { if Some(x) != t && !self.tabs[&x].pinned { self.close_tab(x) } },
            CloseAfter => { let row = self.tabs_of(h); let at = row.iter().position(|x| Some(*x) == t).unwrap_or(0); for x in row.into_iter().skip(at + 1) { if !self.tabs[&x].pinned { self.close_tab(x) } } }
            MoveUp | MoveDown => if let Some(t) = t {
                let row: Vec<u32> = self.tabs_of(h).into_iter().filter(|x| self.tabs[x].pinned == self.tabs[&t].pinned).collect();
                let at = row.iter().position(|x| *x == t).unwrap_or(0);
                let before = if c == MoveUp { match at { 0 => return, n => Some(row[n - 1]) } } else { if at + 1 >= row.len() { return } row.get(at + 2).copied() };
                self.move_tab(t, h, before);
            },
            ToWindow => if let Some(t) = t { self.to_window(t, None) },
            Split => if let Some(t) = t { if self.over(t) != t { self.preview_split(t) } else { self.split_with(t, "") } },
            Unsplit => { if let (Some(w), Some(t)) = (self.win_mut(h), t) { w.splits.retain(|(s, _)| !s.contains(&t)); } self.wake_panes(h); self.dirty() }
            FocusLeft => self.focus_pane(-1),
            FocusRight => self.focus_pane(1),
            NewSpace => self.new_profile(),
            NextSpace => self.step_space(1),
            PrevSpace => self.step_space(-1),
            RenameSpace => { let id = self.win(h).map(|w| w.space).unwrap_or(1); self.rename_space(id) }
            DeleteSpace => { let id = self.win(h).map(|w| w.space).unwrap_or(1); self.ask_remove(id) }
            Find => { let was = self.find_term.clone(); self.show_panel(Mode::Find, &was, "Find on page", None, false); if !was.is_empty() { self.find_start(was) } }
            FindNext => if self.find_term.is_empty() { self.run(Find) } else { self.find_step(true) },
            FindPrev => self.find_step(false),
            Bookmark => if let Some(t) = t.and_then(|t| self.tabs.get(&t)).filter(|t| (address::is_http(&t.url) || t.url.starts_with("file:")) && web::own(&t.url).is_none()) { let (u, n) = (t.url.clone(), self.label(t)); self.own_in_mut(h).bookmarks.toggle(&u, &n, now()); self.marks_changed() },
            Bookmarks => self.internal("bookmarks"),
            History => self.internal("history"),
            Downloads => self.internal("downloads"),
            Extensions => self.internal("extensions"),
            Extension => if let Some(id) = self.exts_of(h).and_then(|e| e.iter().find(|e| e.enabled)).map(|e| e.id.clone()) { self.ext_run(h, &id) },
            Sites => self.internal("sites"),
            Settings => self.internal("settings"),
            ClearData => self.internal("settings#clear-data"),
            ShieldSite => if let Some(site) = t.and_then(|t| address::site(&self.tabs[&t].url)) {
                // uBlock Origin keeps its own list of sites, in its own page.
                if let Some(p) = t.and_then(|t| self.ublock_page(t)) { if let Some(t) = t { self.open_from(t, &p, true); } return; }
                let mut list = l(K::SHIELD_OFF).to_vec();
                if address::host_in(&site, &list) { list.retain(|x| !address::host_in(&site, std::slice::from_ref(x))) } else { list.push(site) }
                settings::put(K::SHIELD_OFF, settings::Val::L(list.into()));
                self.save_settings();
                self.changed(K::SHIELD_OFF);
                self.run(ReloadHard);
            },
        }
    }
    pub fn back(&mut self, t: u32) {
        let Some(v) = self.view(t) else { return };
        if v.can(true) { unsafe { let _ = v.web.GoBack(); } return; }
        if let Some(u) = self.tabs.get_mut(&t).and_then(|t| t.past.pop()) { return self.go(t, &u) }
        // Back from a page a tab was opened for returns to where it came from.
        if let Some(o) = self.tabs[&t].opener.filter(|o| self.tabs.contains_key(o)) { self.close_tab(t); self.activate(o) }
    }
    pub fn can_back(&self, t: u32) -> bool {
        self.tabs.get(&t).is_some_and(|t| t.view.as_ref().is_some_and(|v| v.can(true)) || !t.past.is_empty() || t.opener.is_some_and(|o| self.tabs.contains_key(&o) && !t.url.is_empty()))
    }
    pub fn pin(&mut self, t: u32) { if let Some(t) = self.tabs.get_mut(&t) { if !t.url.is_empty() { t.pinned = !t.pinned } } self.renew_scripts(); self.repaint_tab(t); self.dirty() }
    pub fn mute(&mut self, t: u32) { if let Some(t) = self.tabs.get_mut(&t) { t.muted = !t.muted; if let Some(v) = &t.view { v.mute(t.muted) } } self.repaint_tab(t) }
    pub fn rename(&mut self, t: u32) { let Some(tab) = self.tabs.get(&t) else { return }; let n = self.label(tab); self.ask(Ask::Rename(t), &n, "Empty for the page's own title") }
    pub fn rename_space(&mut self, id: u32) { let n = self.spaces.iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_default(); self.ask(Ask::RenameSpace(id), &n, "Name the profile") }
    /// Sleeps a tab even if it is in front, going to the one before it.
    pub fn put_away(&mut self, t: u32) {
        let Some(h) = self.tabs.get(&t).map(|t| t.win) else { return };
        if self.active(h) == Some(t) {
            let Some(n) = self.tabs_of(h).into_iter().filter(|x| *x != t).max_by_key(|x| self.tabs[x].seen) else { return };
            self.activate(n);
        }
        self.sleep(t);
    }

    /// Applies a setting that has just changed.
    pub fn changed(&mut self, k: K) {
        // An open Settings page shows what was changed by a key or a menu.
        if !self.from_page { for v in self.tabs.values().filter(|t| web::own(&t.url).is_some_and(|n| n.starts_with("settings"))).filter_map(|t| t.view.as_ref()) { v.send("{\"push\":\"settings\"}") } }
        let key = settings::def(k).key;
        if settings::def(k).restart || (settings::def(k).page == "Memory" && settings::def(k).group == "Chromium" && k != K::LOW_MEM) { self.needs_restart = true; }
        if key.starts_with("shield.") {
            self.renew_shield();
            self.renew_scripts();
            if k == K::SHIELD || k == K::BLOCKER || k == K::EXTENSIONS { self.ublock_everywhere() }
        }
        if k == K::GPC || k == K::CLICK_IDS { self.renew_shield(); self.renew_scripts() }
        if k == K::FONT || k == K::FONT_SZ { draw::font_changed() }
        if k == K::PREVIEW || k == K::PREVIEW_PINS { self.renew_scripts() }
        if k == K::MOTION { crate::motion::forget() }
        if k == K::THEME { draw::refresh_theme(); }
        if k == K::HOME_IMAGE || k == K::HOME_BG { self.wall = None }
        if k == K::HOME_SITES || k == K::HOME_COUNT { self.refresh_top() }
        if k == K::HISTORY_DAYS { self.prune() }
        if k == K::GLOBAL_HOTKEY { win::hotkey() }
        for t in self.tabs.values() { if let Some(v) = &t.view { v.apply() } }
        if k == K::ZOOM { for t in self.tabs.keys().copied().collect::<Vec<_>>() { self.zoom_for(t) } }
        for h in self.wins.iter().map(|w| w.id).collect::<Vec<_>>() { win::dress(h); self.place(h); self.repaint(h) }
        self.sweeping();
    }
    pub fn all_changed(&mut self) {
        self.needs_restart = true;
        self.wall = None;
        self.refresh_top();
        draw::font_changed();
        draw::refresh_theme();
        win::hotkey();
        self.renew_shield();
        self.renew_scripts();
        self.ublock_everywhere();
        self.changed(K::THEME);
    }

    // ---- session

    /// A profile just made is in no file yet, and what it keeps would belong to nothing if the program ended here.
    fn save_now(&mut self) { self.save_session(); store::flush(); }
    pub fn save_session(&mut self) {
        if self.keep.1 || self.quitting && self.wins.is_empty() { return; }
        let wins = self.wins.iter().filter(|w| !w.popup).map(|w| {
            let ids: Vec<u32> = w.order.iter().copied().filter(|t| self.tabs.get(t).is_some_and(|t| !t.private && !t.url.is_empty())).collect();
            let at = |t: &u32| ids.iter().position(|x| x == t);
            let (rect, max) = win::placement(w.id);
            KeptWin {
                rect, max, space: w.space,
                tabs: ids.iter().map(|t| { let t = &self.tabs[t]; Kept { url: t.url.clone(), title: t.title.clone(), name: t.name.clone(), pinned: t.pinned, space: t.space, past: t.past.clone(), seen: t.seen } }).collect(),
                active: w.active.iter().filter_map(|(s, t)| at(t).map(|p| (*s, p))).collect(),
                splits: w.splits.iter().filter_map(|(s, r)| s.iter().map(at).collect::<Option<Vec<_>>>().map(|s| (s, r.clone()))).filter(|x| x.0.len() > 1).collect(),
            }
        }).collect();
        if let Ok(v) = serde_json::to_vec(&Session { spaces: self.spaces.clone(), wins }) { store::write("session.json", v) }
    }
    pub fn restore_session(&mut self, urls: Vec<String>) {
        let had = store::look("session.json").is_ok_and(|x| x.is_some());
        let (mut kept, keep) = read_or_keep::<Session>("session.json");
        self.keep.1 = keep;
        kept.spaces.retain(|s| s.id > 0);
        // A session that made no sense names no profiles. What they left is still here, and says which they were.
        let lost = had && !keep && kept.spaces.is_empty();
        if !kept.spaces.is_empty() { self.spaces = kept.spaces; }
        self.mend_spaces();
        if lost { self.adopt_strays() }
        // False when the first profile's can't be read now: the next start tries again.
        for p in self.spaces.iter().skip(1).map(|s| s.profile.clone()).collect::<Vec<_>>() { if self.key(&p) == p { profiles::inherit(&p); } }
        self.sweep_gone();
        self.prune();
        let mode = s(K::STARTUP);
        for mut k in kept.wins {
            // Pins stay whatever the start is.
            if &*mode != "continue" { k.tabs.retain(|t| t.pinned); k.active.clear(); k.splits.clear(); }
            if &*mode != "continue" && !self.wins.is_empty() && k.tabs.is_empty() { continue; }
            let h = win::create(self, Some(k.rect), false, false);
            if k.max { win::maximize(h) }
            let ids: Vec<u32> = k.tabs.into_iter().map(|t| self.restore(h, t)).collect();
            let known = self.spaces.iter().any(|s| s.id == k.space);
            let first = self.spaces[0].id;
            if let Some(w) = self.win_mut(h) {
                w.space = if known { k.space } else { first };
                w.active = k.active.into_iter().filter_map(|(s, p)| ids.get(p).map(|t| (s, *t))).collect();
                w.splits = k.splits.into_iter().filter_map(|(s, r)| s.iter().map(|p| ids.get(*p).copied()).collect::<Option<Vec<_>>>().filter(|s| s.len() == r.len() && s.len() > 1).map(|s| (s, r))).collect();
            }
        }
        if self.wins.is_empty() { win::create(self, None, false, false); }
        for h in self.wins.iter().map(|w| w.id).collect::<Vec<_>>() {
            self.own_in_mut(h);
            let home = (&*mode == "home").then(|| address::url_from(&s(K::HOMEPAGE))).flatten();
            match self.active(h).filter(|t| self.tabs.contains_key(t)) {
                Some(t) if urls.is_empty() => self.activate(t),
                Some(_) => {}
                None if home.is_some() && urls.is_empty() => { let t = self.add(h, &web::real(&home.unwrap()), false, None); self.activate(t) }
                None if urls.is_empty() => self.new_tab(h, false),
                None => {}
            }
        }
        for u in urls { self.open_in_front(&u); }
    }
    pub fn ask_quit(&mut self) {
        let Some(h) = self.front() else { return };
        if b(K::CONFIRM_QUIT) && self.tabs.len() > 1 { later(move || if win::confirm(h, "Quit Rusearch?") { post(App::quit) }) } else { self.quit() }
    }
    pub fn quit(&mut self) {
        if std::mem::replace(&mut self.quitting, true) { return; }
        self.close_panel();
        self.save_session();
        self.downloads.save();
        for w in &self.wins { win::hide(w.id) }
        if b(K::EXIT_HISTORY) { self.every_history(|h| h.clear(None)) }
        let mut what: Vec<&str> = vec![];
        if b(K::EXIT_HISTORY) { what.push("history") }
        if b(K::EXIT_COOKIES) { what.push("cookies") }
        if b(K::EXIT_CACHE) { what.push("cache") }
        if what.is_empty() { return self.end() }
        let mut left = self.used.clone();
        for t in self.tabs.values().filter(|t| !t.private && t.view.is_some()).map(|t| t.id).collect::<Vec<_>>() {
            let p = self.profile_of(t);
            if left.remove(&p) && self.clear_chromium(t, &what, None, |a| a.cleared()) { self.clearing += 1 }
        }
        self.state.wipe = left;
        self.state.wipe_what = what.iter().map(|s| s.to_string()).collect();
        self.save_state();
        if self.clearing == 0 { self.end() } else { unsafe { SetTimer(Some(hub()), T_QUIT, 8000, None); } }
    }
    fn cleared(&mut self) { self.clearing = self.clearing.saturating_sub(1); if self.clearing == 0 { self.end() } }
    pub fn end(&mut self) {
        for t in self.tabs.values_mut() { if let Some(v) = t.view.take() { v.close() } }
        self.wins.clear();
        unsafe { PostQuitMessage(0) }
    }
    /// Clears Chromium's data in one profile. False if it can't.
    pub fn clear_chromium(&self, t: u32, what: &[&str], since: Option<u64>, done: impl FnOnce(&mut App) + 'static) -> bool {
        let Some(p) = self.profile_at(t).and_then(|p| windows::core::Interface::cast::<ICoreWebView2Profile2>(&p).ok()) else { return false };
        let mut kinds = COREWEBVIEW2_BROWSING_DATA_KINDS::default();
        for w in what { kinds |= match *w {
            "history" => COREWEBVIEW2_BROWSING_DATA_KINDS_BROWSING_HISTORY,
            "cookies" => COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE,
            "cache" => COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE,
            "passwords" => COREWEBVIEW2_BROWSING_DATA_KINDS_PASSWORD_AUTOSAVE,
            "autofill" => COREWEBVIEW2_BROWSING_DATA_KINDS_GENERAL_AUTOFILL,
            "downloads" => COREWEBVIEW2_BROWSING_DATA_KINDS_DOWNLOAD_HISTORY,
            _ => continue } }
        let h = webview2_com::ClearBrowsingDataCompletedHandler::create(Box::new(move |_| { post(done); Ok(()) }));
        unsafe { match since {
            Some(s) => p.ClearBrowsingDataInTimeRange(kinds, s as f64, now() as f64 + 60.0, &h),
            None => p.ClearBrowsingData(kinds, &h),
        }.is_ok() }
    }
    /// One live page per profile.
    pub fn live_profiles(&self) -> Vec<u32> {
        let mut seen = HashSet::new();
        self.tabs.values().filter(|t| !t.private && t.view.is_some() && seen.insert(self.profile_of(t.id))).map(|t| t.id).collect()
    }
}

pub fn extensions_in(list: &ICoreWebView2BrowserExtensionList) -> Vec<ICoreWebView2BrowserExtension> {
    let mut n = 0;
    unsafe { let _ = list.Count(&mut n); (0..n).filter_map(|i| list.GetValueAtIndex(i).ok()).collect() }
}

/// One of our files as it stands. One that makes no sense is set aside and begun again; for one that is there and
/// can't be opened the answer is also true, and then it is never saved over.
fn read_or_keep<T: Default + serde::de::DeserializeOwned>(file: &str) -> (T, bool) {
    match store::look(file) {
        Ok(None) => (T::default(), false),
        Ok(Some(x)) => match serde_json::from_slice(&x) { Ok(v) => (v, false), Err(_) => { store::write(&format!("{file}.damaged"), x); (T::default(), false) } },
        Err(_) => (T::default(), true),
    }
}
fn tops(h: &History) -> Vec<(String, String)> { if b(K::HOME_SITES) { h.top_sites(i(K::HOME_COUNT) as usize) } else { vec![] } }
fn avatar(name: &str) -> String { format!("avatars/{name}") }
fn icon_file(site: &str) -> String { format!("icons/{}.png", site.replace(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-', "_")) }
/// A script file is one function; this makes calling it an expression.
fn script(js: &str) -> String { format!("({})", js.trim().trim_end_matches(';')) }
fn zoom_step(z: f64, up: bool) -> f64 {
    const STEPS: &[f64] = &[0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];
    if up { STEPS.iter().copied().find(|s| *s > z + 0.01).unwrap_or(5.0) } else { STEPS.iter().rev().copied().find(|s| *s < z - 0.01).unwrap_or(0.25) }
}

thread_local! { static AGAIN: Cell<bool> = const { Cell::new(false) }; }
/// Open again once this one has quit.
pub fn restart() { AGAIN.set(true) }
pub fn restarting() -> bool { AGAIN.get() }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_session_that_cannot_be_read_is_kept() {
        store::test_init();
        let (s, keep) = read_or_keep::<Session>("session.none");
        assert!(s.spaces.is_empty() && !keep);
        store::write("session.fine", br#"{"spaces":[{"id":1,"name":"Home","profile":""},{"id":2,"name":"Work","profile":"P2"}]}"#.to_vec());
        let (s, keep) = read_or_keep::<Session>("session.fine");
        assert!(s.spaces.len() == 2 && s.spaces[1].profile == "P2" && s.spaces[1].colour.is_empty() && !keep);
        assert!(store::read("session.fine.damaged").is_none());
        // Cut short: set aside whole, and begun again.
        store::write("session.cut", br#"{"spaces":[{"id":1,"na"#.to_vec());
        let (s, keep) = read_or_keep::<Session>("session.cut");
        assert!(s.spaces.is_empty() && !keep);
        assert_eq!(store::read("session.cut.damaged").unwrap(), br#"{"spaces":[{"id":1,"na"#);
        // There, and not to be opened: never saved over, and nothing set aside.
        std::fs::create_dir_all(store::dir().join("session.held")).unwrap();
        let (s, keep) = read_or_keep::<Session>("session.held");
        assert!(s.spaces.is_empty() && keep && store::read("session.held.damaged").is_none());
    }
}
