//! What happens to pages out of sight.
//!
//! A page is worth more kept than reloaded, so the steps go from the ones you
//! cannot notice to the one you can, and each waits for a reason:
//!
//! 1. Hidden: left alone. Going back and forth costs nothing.
//! 2. Hidden a while: paused. It stops running and stays in memory, as it was.
//!    Windows is told to take from it first, should it ever need to.
//! 3. The PC is getting short: hidden pages drop their caches, and what paused
//!    ones hold may be compressed or written out. Coming back is still no reload.
//! 4. The PC is short: one page at a time is unloaded, the biggest that has been
//!    out of use longest, with a pause to see whether that was enough.

use crate::app::{now, post, App, Tab};
use crate::settings::{b, i, is, l, K};
use crate::{address, web};
use std::collections::{HashMap, HashSet};
use webview2_com::GetProcessExtendedInfosCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::ProcessStatus::{EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::*;

const MB: u64 = 1 << 20;
fn doing(n: u32) { crate::DOING.store(n, std::sync::atomic::Ordering::Relaxed) }

#[derive(Clone, Copy, PartialEq, PartialOrd, Debug, Default)]
pub enum Room { #[default] Plenty, Tight, Short }

/// `total` and `free` memory, then the same of what Windows can promise at all: memory and
/// page file together. The second can run out with memory still free, and then programs fail.
pub fn room(total: u64, free: u64, most: u64, left: u64) -> Room {
    let under = |x: u64, all: u64, part: u64, cap: u64| x < (all * part / 100).min(cap * MB);
    if under(free, total, 7, 1024) || under(left, most, 4, 768) { Room::Short }
    else if under(free, total, 16, 2560) || under(left, most, 10, 2048) { Room::Tight }
    else { Room::Plenty }
}
fn room_now() -> Room {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    if unsafe { GlobalMemoryStatusEx(&mut m) }.is_err() { return Room::Plenty; }
    room(m.ullTotalPhys, m.ullAvailPhys, m.ullTotalPageFile, m.ullAvailPageFile)
}

pub struct Rest { pub tab: u32, pub idle: u64, pub mb: u64, pub pinned: bool }
/// Which page to unload. Pinned ones only when there is no other, and none you were just on.
pub fn victim(all: &[Rest], least: u64) -> Option<u32> {
    // Half a gigabyte idle for ten minutes goes before fifty megabytes idle for an hour.
    all.iter().filter(|r| r.idle >= least).max_by_key(|r| (!r.pinned, r.idle.min(86400) * (r.mb + 40))).map(|r| r.tab)
}

#[derive(Default)]
pub struct Memory {
    /// The processes each page runs in, by tab.
    homes: HashMap<u32, Vec<u32>>,
    /// Those told to give way, and those already written out.
    low: HashSet<u32>,
    out: HashSet<u32>,
    pub room: Room,
    asked: bool,
}

fn open<R>(pid: u32, rights: PROCESS_ACCESS_RIGHTS, f: impl FnOnce(windows::Win32::Foundation::HANDLE) -> R) -> Option<R> {
    unsafe { let p = OpenProcess(rights, false, pid).ok()?; let r = f(p); let _ = CloseHandle(p); Some(r) }
}
/// Windows takes memory from the lowest first, and not at all while there is enough.
fn priority(pid: u32, low: bool) -> bool {
    open(pid, PROCESS_SET_INFORMATION, |p| unsafe {
        let m = MEMORY_PRIORITY_INFORMATION { MemoryPriority: if low { MEMORY_PRIORITY_VERY_LOW } else { MEMORY_PRIORITY_NORMAL } };
        SetProcessInformation(p, ProcessMemoryPriority, (&raw const m).cast(), size_of_val(&m) as u32).is_ok()
    }).unwrap_or(false)
}
fn size(pid: u32) -> u64 {
    open(pid, PROCESS_QUERY_LIMITED_INFORMATION, |p| unsafe {
        let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
        let _ = GetProcessMemoryInfo(p, (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), size_of_val(&c) as u32);
        c.PrivateUsage.max(c.WorkingSetSize) as u64 / MB
    }).unwrap_or(0)
}

/// Processes that hold whole pages, and the main frames of those.
fn read(all: ICoreWebView2ProcessExtendedInfoCollection) -> Result<Vec<(u32, Vec<u32>)>> {
    unsafe {
        let mut n = 0;
        all.Count(&mut n)?;
        let mut out = vec![];
        for x in 0..n {
            doing(11);
            let e = all.GetValueAtIndex(x)?;
            let p = e.ProcessInfo()?;
            let mut kind = COREWEBVIEW2_PROCESS_KIND::default();
            p.Kind(&mut kind)?;
            if kind != COREWEBVIEW2_PROCESS_KIND_RENDERER { continue; }
            let mut pid = 0;
            p.ProcessId(&mut pid)?;
            let mut frames = vec![];
            doing(12);
            let it = e.AssociatedFrameInfos()?.GetIterator()?;
            let mut has = windows::core::BOOL(0);
            it.HasCurrent(&mut has)?;
            // Both walks have an end of their own: this runs where the windows do, and must not depend on theirs.
            for _ in 0..500 {
                if !has.as_bool() { break; }
                doing(13);
                let f = it.GetCurrent()?;
                doing(14);
                let f = f.cast::<ICoreWebView2FrameInfo2>()?;
                doing(15);
                // Only pages themselves. Asking a frame for the one it is in (ParentFrameInfo) has
                // WebView2 158 read memory that isn't there, so a process with nothing but frames is left alone.
                let mut what = COREWEBVIEW2_FRAME_KIND::default();
                f.FrameKind(&mut what)?;
                if what == COREWEBVIEW2_FRAME_KIND_MAIN_FRAME {
                    doing(16);
                    let mut id = 0;
                    f.FrameId(&mut id)?;
                    if !frames.contains(&id) { frames.push(id) }
                }
                doing(17);
                it.MoveNext(&mut has)?;
            }
            out.push((pid as u32, frames));
        }
        Ok(out)
    }
}

impl App {
    /// A page that has something to do though nobody is looking.
    fn busy(&self, t: &Tab) -> bool {
        t.sound || t.newwin.is_some() || t.making || t.loading > 0 || self.downloads.busy(t.id)
            || address::host(&t.url).is_some_and(|x| address::host_in(x, &l(K::AWAKE)))
    }

    /// Now and then, while there is a page out of sight.
    pub fn tend(&mut self) {
        if !b(K::SLEEP) { return; }
        let at = now();
        doing(1);
        let room = room_now();
        self.memory.room = room;
        // Which page is where changes with every visit, and asking is cheap.
        self.locate();
        doing(3);

        let pause = i(K::FREEZE_MIN) as u64 * 60;
        let resting: Vec<u32> = self.tabs.values().filter(|t| t.view.as_ref().is_some_and(|v| !v.shown) && !self.busy(t)).map(|t| t.id).collect();
        for id in &resting {
            let Some(t) = self.tabs.get_mut(id) else { continue };
            let idle = at.saturating_sub(t.seen);
            let alerts = t.alerts;
            let Some(v) = &mut t.view else { continue };
            // What tells you of new messages has to keep running to do it.
            if pause > 0 && !alerts && (idle >= pause || room > Room::Plenty && idle >= 60) { v.freeze() }
            else if room > Room::Plenty && b(K::LOW_MEM) && idle >= 30 { v.slim() }
        }
        self.settle();

        doing(4);
        let most = i(K::SLEEP_MIN) as u64 * 60;
        let rests: Vec<Rest> = resting.iter().filter_map(|t| self.tabs.get(t)).filter(|t| !t.private && !(t.typed && b(K::SLEEP_FORMS)) && (!t.pinned || b(K::SLEEP_PINS)))
            .map(|t| Rest { tab: t.id, idle: at.saturating_sub(t.seen), pinned: t.pinned, mb: self.size_of(t.id) }).collect();
        let live = self.tabs.values().filter(|t| t.view.is_some()).count();
        let over = i(K::MAX_LIVE) > 0 && live > i(K::MAX_LIVE) as usize;
        let short = match &*crate::settings::s(K::UNLOAD) { "early" => room >= Room::Tight, "never" => false, _ => room == Room::Short };
        // One, then a look at whether it was enough: many at once would all come back at once.
        let gone = if most > 0 { rests.iter().find(|r| r.idle >= most).map(|r| r.tab) } else { None }
            .or_else(|| if short { victim(&rests, 120) } else if over { victim(&rests, 300) } else { None });
        if let Some(t) = gone { self.sleep(t) }
        doing(5);
    }
    fn size_of(&self, t: u32) -> u64 { self.memory.homes.get(&t).map_or(80, |p| p.iter().map(|p| size(*p)).sum()) }

    fn locate(&mut self) {
        if self.memory.asked || !b(K::GIVE) { return; }
        let Some(env) = web::env().and_then(|e| e.cast::<ICoreWebView2Environment13>().ok()) else { return };
        let done = GetProcessExtendedInfosCompletedHandler::create(Box::new(|_, all| {
            doing(10);
            let found = all.and_then(|a| read(a).ok()).unwrap_or_default();
            doing(20);
            post(move |a| a.located(found));
            Ok(())
        }));
        doing(2);
        self.memory.asked = unsafe { env.GetProcessExtendedInfos(&done) }.is_ok();
    }
    fn located(&mut self, found: Vec<(u32, Vec<u32>)>) {
        self.memory.asked = false;
        doing(21);
        let mut by = HashMap::new();
        for t in self.tabs.values() { if let Some(f) = t.view.as_ref().and_then(|v| v.frame()) { by.insert(f, t.id); } }
        self.memory.homes.clear();
        doing(22);
        let mut alive = HashSet::new();
        for (pid, frames) in found {
            alive.insert(pid);
            for f in frames { if let Some(t) = by.get(&f) { self.memory.homes.entry(*t).or_default().push(pid); } }
        }
        self.memory.low.retain(|p| alive.contains(p));
        self.memory.out.retain(|p| alive.contains(p));
        self.settle();
    }
    /// Tells Windows which processes only hold pages at rest.
    fn settle(&mut self) {
        doing(30);
        let (mut rest, mut used) = (HashSet::new(), HashSet::new());
        for (t, pids) in &self.memory.homes {
            let still = self.tabs.get(t).and_then(|t| t.view.as_ref()).is_some_and(|v| v.frozen);
            if still { rest.extend(pids.iter().copied()) } else { used.extend(pids.iter().copied()) }
        }
        rest.retain(|p| !used.contains(p));
        let m = &mut self.memory;
        let squeeze = match &*crate::settings::s(K::SQUEEZE) { "always" => true, "never" => false, _ => m.room > Room::Plenty };
        for p in &rest {
            if !m.low.contains(p) && priority(*p, true) { m.low.insert(*p); }
            if squeeze && m.out.insert(*p) { open(*p, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA, |p| unsafe { EmptyWorkingSet(p).is_ok() }); }
        }
        for p in m.low.iter().filter(|p| !rest.contains(p)).copied().collect::<Vec<_>>() { priority(p, false); m.low.remove(&p); m.out.remove(&p); }
    }
    /// Before a page comes into view, so that it is itself again by the time it does.
    pub fn wake(&mut self, t: u32) {
        if let Some(pids) = self.memory.homes.get(&t) {
            for p in pids { if self.memory.low.remove(p) { priority(*p, false); } self.memory.out.remove(p); }
        }
        if let Some(v) = self.view_mut(t) { v.thaw() }
    }
    /// The pointer has stopped on a tab: it is probably next.
    pub fn expect(&mut self) {
        if !b(K::EXPECT) { return; }
        let Some(t) = self.wins.iter().find_map(|w| match w.hover { Some(crate::win::Hit::Tab(t)) => Some(t), _ => None }) else { return };
        if self.shown(t) { return; }
        match self.tabs.get(&t).map(|t| (t.view.is_some(), t.url.starts_with("http"))) {
            Some((true, _)) => { self.wake(t); if let Some(t) = self.tabs.get_mut(&t) { t.seen = now().saturating_sub(1); } }
            Some((false, true)) if self.memory.room == Room::Plenty && !is(K::UNLOAD, "early") => { self.ensure(t); self.sweeping() }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GB: u64 = 1 << 30;

    #[test]
    fn enough_is_enough() {
        assert_eq!(room(16 * GB, 8 * GB, 24 * GB, 12 * GB), Room::Plenty);
        assert_eq!(room(8 * GB, 2 * GB, 12 * GB, 4 * GB), Room::Plenty);
        // A quarter free of a lot is a lot, even where the share is small.
        assert_eq!(room(64 * GB, 4 * GB, 80 * GB, 10 * GB), Room::Plenty);
    }
    #[test]
    fn running_out() {
        assert_eq!(room(8 * GB, GB, 12 * GB, 4 * GB), Room::Tight);
        assert_eq!(room(8 * GB, GB / 2, 12 * GB, 4 * GB), Room::Short);
        assert_eq!(room(16 * GB, 8 * GB, 16 * GB, GB / 4), Room::Short, "memory is free, but none can be promised");
        assert_eq!(room(16 * GB, 2 * GB, 24 * GB, 8 * GB), Room::Tight);
    }
    #[test]
    fn who_goes_first() {
        let r = |tab, idle, mb, pinned| Rest { tab, idle, mb, pinned };
        assert_eq!(victim(&[r(1, 3600, 50, false), r(2, 600, 900, false)], 120), Some(2), "a big one before a small one");
        assert_eq!(victim(&[r(1, 7200, 100, false), r(2, 600, 100, false)], 120), Some(1), "else the one longest out of use");
        assert_eq!(victim(&[r(1, 9000, 900, true), r(2, 300, 50, false)], 120), Some(2), "pinned ones last");
        assert_eq!(victim(&[r(1, 9000, 900, true)], 120), Some(1));
        assert_eq!(victim(&[r(1, 60, 2000, false)], 120), None, "never one you were just on");
    }
}
