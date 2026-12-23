//! What happens to pages out of sight.
//!
//! A page is worth more kept than reloaded, so the steps go from the ones you
//! cannot notice to the one you can, and each waits for a reason:
//!
//! 1. Hidden: left alone. Going back and forth costs nothing.
//! 2. Hidden a while: it throws away what it has no more use for, and is then paused.
//!    It stops running and stays loaded as it was, and Windows takes most of it out of RAM. Coming back takes a tenth of a second.
//! 3. The PC is getting short: tabs are paused sooner, and hidden ones that can't
//!    be drop their caches. Coming back is still no reload.
//! 4. The PC is short: one page at a time is unloaded, the one longest out of use,
//!    with a pause to see whether that was enough.
//!
//! Which process holds which page is left alone: asking WebView2 158 for it made the
//! program crash or stop, and pausing already does what it was wanted for.

use crate::app::{now, App, Tab};
use crate::settings::{b, i, is, l, K};
use crate::address;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

const MB: u64 = 1 << 20;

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

pub struct Rest { pub tab: u32, pub idle: u64, pub pinned: bool }
/// Which page to unload. Pinned ones only when there is no other, and none you were just on.
pub fn victim(all: &[Rest], least: u64) -> Option<u32> {
    all.iter().filter(|r| r.idle >= least).max_by_key(|r| (!r.pinned, r.idle)).map(|r| r.tab)
}

#[derive(Default)]
pub struct Memory { pub room: Room }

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
        let room = room_now();
        self.memory.room = room;

        let pause = i(K::FREEZE_MIN) as u64 * 60;
        let resting: Vec<u32> = self.tabs.values().filter(|t| t.view.as_ref().is_some_and(|v| !v.shown) && !self.busy(t)).map(|t| t.id).collect();
        for id in &resting {
            let Some(t) = self.tabs.get_mut(id) else { continue };
            let idle = at.saturating_sub(t.seen);
            let alerts = t.alerts;
            let Some(v) = &mut t.view else { continue };
            // What tells you of new messages has to keep running to do it.
            let pause = if room > Room::Plenty { pause.min(60) } else { pause };
            // Paused, a page can't tidy up after itself, so it does that a sweep ahead.
            if pause > 0 && !alerts && idle + 25 >= pause && !v.tidied && !v.frozen && b(K::TIDY) { v.tidy() }
            else if pause > 0 && !alerts && idle >= pause { v.freeze() }
            else if room > Room::Plenty && b(K::LOW_MEM) && idle >= 30 { v.slim() }
        }

        let most = i(K::SLEEP_MIN) as u64 * 60;
        let rests: Vec<Rest> = resting.iter().filter_map(|t| self.tabs.get(t)).filter(|t| !t.private && !(t.typed && b(K::SLEEP_FORMS)) && (!t.pinned || b(K::SLEEP_PINS)))
            .map(|t| Rest { tab: t.id, idle: at.saturating_sub(t.seen), pinned: t.pinned }).collect();
        let live = self.tabs.values().filter(|t| t.view.is_some()).count();
        let over = i(K::MAX_LIVE) > 0 && live > i(K::MAX_LIVE) as usize;
        let short = match &*crate::settings::s(K::UNLOAD) { "early" => room >= Room::Tight, "never" => false, _ => room == Room::Short };
        // One, then a look at whether it was enough: many at once would all come back at once.
        let gone = if most > 0 { rests.iter().find(|r| r.idle >= most).map(|r| r.tab) } else { None }
            .or_else(|| if short { victim(&rests, 120) } else if over { victim(&rests, 300) } else { None });
        if let Some(t) = gone { self.sleep(t) }
    }
    /// Before a page comes into view, so that it is itself again by the time it does.
    pub fn wake(&mut self, t: u32) {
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
        let r = |tab, idle, pinned| Rest { tab, idle, pinned };
        assert_eq!(victim(&[r(1, 7200, false), r(2, 600, false)], 120), Some(1), "the one longest out of use");
        assert_eq!(victim(&[r(1, 9000, true), r(2, 300, false)], 120), Some(2), "pinned ones last");
        assert_eq!(victim(&[r(1, 9000, true)], 120), Some(1));
        assert_eq!(victim(&[r(1, 60, false)], 120), None, "never one you were just on");
    }
}
