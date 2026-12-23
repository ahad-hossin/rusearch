//! Keeps uBlock Origin in every profile, or out of it, as the settings say.
//!
//! The built-in blocker covers the first pages while uBlock Origin is unpacked
//! and reads its lists, and goes on if Chromium won't have it.

use crate::app::{extensions_in, post, post_remote, App};
use crate::settings::{self, b, is, K};
use crate::{ubo, web};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::Interface;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Added { pub id: String, pub name: String, pub version: String, pub off: bool }

/// The work on them, by profile.
#[derive(Default)]
pub struct Work {
    /// Those that are as they should be.
    seen: HashSet<String>,
    /// Which piece of work is on, and when it last got anywhere.
    busy: HashMap<String, (u64, std::time::Instant)>,
    /// Asked for while busy.
    again: HashSet<String>,
    failed: HashMap<String, u8>,
    /// How often one was seen turned off by itself.
    off: HashMap<String, u8>,
    turn: u64,
}

pub fn major() -> u32 { web::version().split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0) }

impl App {
    fn ublock_root(&self) -> PathBuf { self.data.join("ublock") }
    fn ublock_want(&self) -> Option<&'static ubo::Choice> {
        if !b(K::SHIELD) || !b(K::EXTENSIONS) || is(K::BLOCKER, "builtin") { return None; }
        ubo::bundled(&self.ublock_root(), major())
    }
    /// uBlock Origin is in and doing the blocking, so ours would do it twice.
    pub fn ublock_blocks(&self) -> bool {
        b(K::SHIELD) && b(K::EXTENSIONS) && is(K::BLOCKER, "ublock") && self.state.ublock.values().any(|a| !a.off)
    }
    pub fn ublock_page(&self, t: u32) -> Option<String> {
        let a = self.state.ublock.get(&self.profile_of(t)).filter(|a| !a.off)?;
        self.ublock_blocks().then(|| format!("chrome-extension://{}/dashboard.html", a.id))
    }
    pub fn ublock_everywhere(&mut self) {
        self.ublock.seen.clear();
        self.ublock.failed.clear();
        for t in self.tabs.values().filter(|t| t.view.is_some()).map(|t| t.id).collect::<Vec<_>>() { self.ublock_check(t) }
    }
    /// Once a session for each profile, and again when the settings change.
    ///
    /// Chromium puts extensions in and out in its own time, and the settings can change
    /// meanwhile. So for a profile there is one step at a time: look at what is there, do the
    /// one thing that is most wrong, and look again.
    pub fn ublock_check(&mut self, t: u32) {
        if self.view(t).is_none_or(|v| v.bare) { return; }
        let profile = self.profile_of(t);
        if self.ublock.seen.contains(&profile) { return; }
        if self.ublock_want().is_none() && !self.state.ublock.contains_key(&profile) && self.state.ublock_ids.is_empty() { return; }
        // A step whose page was closed may never answer.
        if self.ublock.busy.get(&profile).is_some_and(|(_, since)| since.elapsed().as_secs() < 30) { self.ublock.again.insert(profile); return; }
        self.ublock.turn += 1;
        let turn = self.ublock.turn;
        self.ublock.busy.insert(profile.clone(), (turn, std::time::Instant::now()));
        self.ublock_look(profile, turn);
    }
    /// Whether this is still the work going on for the profile, which it then has more time for.
    fn ublock_mine(&mut self, profile: &str, turn: u64) -> bool {
        self.ublock.busy.get_mut(profile).filter(|b| b.0 == turn).map(|b| b.1 = std::time::Instant::now()).is_some()
    }
    fn ublock_profile(&self, profile: &str) -> Option<ICoreWebView2Profile7> {
        self.tabs.values().filter(|x| self.profile_of(x.id) == profile).filter_map(|x| x.view.as_ref()).filter(|v| !v.bare).find_map(|v| v.profile()?.cast().ok())
    }
    fn ublock_done(&mut self, profile: String, turn: u64, right: bool) {
        trace!("ublock {turn}: done, right {right}");
        if !self.ublock_mine(&profile, turn) { return; }
        self.exts_refresh(&profile);
        self.ublock.busy.remove(&profile);
        let again = self.ublock.again.remove(&profile);
        if right && !again { self.ublock.seen.insert(profile); return; }
        // For want of a page the next one asks. If not, the settings changed.
        let live = self.tabs.values().filter(|t| t.view.as_ref().is_some_and(|v| !v.bare)).map(|t| t.id).find(|t| self.profile_of(*t) == profile);
        if let Some(t) = live.filter(|_| again) { self.ublock_check(t) }
    }
    fn ublock_look(&mut self, profile: String, turn: u64) {
        if !self.ublock_mine(&profile, turn) { return; }
        let Some(p) = self.ublock_profile(&profile) else { return self.ublock_done(profile, turn, false) };
        let who = profile.clone();
        let r = unsafe { p.GetBrowserExtensions(&ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_, list| {
            let all: Option<Vec<_>> = list.map(|l| extensions_in(&l).into_iter().map(|e| (web::text(|p| e.Id(p)), web::flag(|p| e.IsEnabled(p)), e)).collect());
            post(move |a| match all { Some(all) => a.ublock_found(who, turn, all), None => a.ublock_done(who, turn, false) });
            Ok(())
        }))) };
        if r.is_err() { self.ublock_done(profile, turn, false) }
    }
    fn ublock_found(&mut self, profile: String, turn: u64, all: Vec<(String, bool, ICoreWebView2BrowserExtension)>) {
        trace!("ublock {turn}: want {:?}, have {:?}, known {:?}, there {:?}", self.ublock_want().map(|w| w.name), self.state.ublock.get(&profile).map(|a| (&a.id, a.off)), self.state.ublock_ids, all.iter().map(|x| (&x.0, x.1)).collect::<Vec<_>>());
        if !self.ublock_mine(&profile, turn) { return; }
        let have = self.state.ublock.get(&profile).cloned();
        // From before there was a list of these.
        if let Some(h) = &have { self.state.ublock_ids.entry(h.id.clone()).or_insert_with(|| h.name.clone()); }
        let want = self.ublock_want();
        // Ours by what Chromium called them when they went in. One put in by hand is left alone.
        let ours: Vec<_> = all.into_iter().filter_map(|(id, on, e)| Some((self.state.ublock_ids.get(&id)?.clone(), id, on, e))).collect();
        // uBlock Origin starts itself over just after it goes in, and is off meanwhile. That is no
        // refusal, and taken out just then it comes back. Off for four seconds, it is off.
        if ours.iter().any(|o| !o.2 && !have.as_ref().is_some_and(|h| h.off && h.id == o.1)) {
            let n = self.ublock.off.entry(profile.clone()).or_default();
            *n += 1;
            if *n <= 6 { return Self::ublock_look_in(profile, turn, 700); }
        }
        self.ublock.off.remove(&profile);
        if have.as_ref().is_some_and(|h| want.is_none_or(|w| w.name != h.name) || !ours.iter().any(|o| o.1 == h.id)) {
            self.state.ublock.remove(&profile);
            self.save_state();
            self.renew_shield();
        }
        if let Some((_, _, _, e)) = ours.iter().find(|o| want.is_none_or(|w| w.name != o.0)) {
            let who = profile.clone();
            let r = unsafe { e.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(move |r| {
                trace!("ublock {turn}: taken out: {r:?}");
                post(move |a| if r.is_ok() { Self::ublock_late(&who); a.ublock_look(who, turn) } else { a.ublock_done(who, turn, false) });
                Ok(())
            }))) };
            if r.is_err() { self.ublock_done(profile, turn, false) }
            return;
        }
        let Some(w) = want else { return self.ublock_done(profile, turn, true) };
        if let (Some((_, _, on, _)), Some(h)) = (ours.first(), have.filter(|h| h.version == w.version)) {
            // Right as it is, or turned off by hand.
            if *on || h.off { return self.ublock_done(profile, turn, true); }
            // In, but not allowed to run: this Chromium has given up on it.
            if w.name == ubo::ORIGINAL.name && ubo::refused(&self.ublock_root(), major()).is_ok() { return self.ublock_look(profile, turn); }
        }
        // An update of the same one goes over it, which keeps what was set up in it.
        let (root, major) = (self.ublock_root(), major());
        std::thread::spawn(move || {
            let dir = ubo::install(&root, major).ok().flatten();
            post_remote(move |a| match dir { Some(d) => a.ublock_load(profile, turn, w, d), None => a.ublock_failed(profile, turn, w, false) });
        });
    }
    fn ublock_load(&mut self, profile: String, turn: u64, w: &'static ubo::Choice, dir: PathBuf) {
        if !self.ublock_mine(&profile, turn) { return; }
        // The settings changed while it was unpacked.
        if self.ublock_want().is_none_or(|n| n.name != w.name) { return self.ublock_look(profile, turn); }
        let Some(p) = self.ublock_profile(&profile) else { return self.ublock_done(profile, turn, false) };
        let who = profile.clone();
        let r = unsafe { p.AddBrowserExtension(&web::h(&dir.to_string_lossy()), &ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |r, e| {
            trace!("ublock {turn}: {} put in: {r:?}", w.name);
            let got = r.ok().and(e).map(|e| (web::text(|p| e.Id(p)), web::flag(|p| e.IsEnabled(p))));
            post(move |a| a.ublock_added(who, turn, w, got));
            Ok(())
        }))) };
        if r.is_err() { self.ublock_failed(profile, turn, w, true) }
    }
    fn ublock_added(&mut self, profile: String, turn: u64, w: &'static ubo::Choice, got: Option<(String, bool)>) {
        // Known as ours whatever became of the work, so that it can be taken out again.
        if let Some((id, _)) = &got { self.state.ublock_ids.insert(id.clone(), w.name.into()); self.save_state(); }
        if !self.ublock_mine(&profile, turn) { return; }
        let Some((id, true)) = got else { return self.ublock_failed(profile, turn, w, true) };
        self.ublock.failed.remove(&profile);
        Self::ublock_late(&profile);
        self.state.ublock.insert(profile.clone(), Added { id, name: w.name.into(), version: w.version.into(), off: false });
        self.save_state();
        self.renew_shield();
        if self.ublock_want().is_some_and(|n| n.name == w.name) { self.ublock_done(profile, turn, true) } else { self.ublock_look(profile, turn) }
    }
    /// Once or twice may be bad timing, such as a file another program holds. The third time is a no.
    fn ublock_failed(&mut self, profile: String, turn: u64, w: &'static ubo::Choice, chromium: bool) {
        if !self.ublock_mine(&profile, turn) { return; }
        trace!("ublock {turn}: failed, by Chromium {chromium}");
        let n = self.ublock.failed.entry(profile.clone()).or_default();
        *n += 1;
        if *n >= 3 {
            self.ublock.failed.remove(&profile);
            if chromium && w.name == ubo::ORIGINAL.name && ubo::refused(&self.ublock_root(), major()).is_ok() { return self.ublock_look(profile, turn); }
            return self.ublock_done(profile, turn, true);
        }
        let wait = 2000 * *n as u64;
        Self::ublock_look_in(profile, turn, wait);
    }
    fn ublock_look_in(profile: String, turn: u64, ms: u64) {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            post_remote(move |a| a.ublock_look(profile, turn));
        });
    }
    /// Once more a while after every change, to see that it held.
    fn ublock_late(profile: &str) {
        let profile = profile.to_string();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(3));
            post_remote(move |a| {
                a.ublock.seen.remove(&profile);
                let live = a.tabs.values().filter(|t| t.view.as_ref().is_some_and(|v| !v.bare)).map(|t| t.id).find(|t| a.profile_of(*t) == profile);
                if let Some(t) = live { a.ublock_check(t) }
            });
        });
    }
    /// The Extensions page switched something, or took it out.
    pub fn extension_changed(&mut self, id: &str, on: Option<bool>) {
        if !self.state.ublock.values().any(|a| a.id == id) { return; }
        match on {
            Some(on) => { for a in self.state.ublock.values_mut().filter(|a| a.id == id) { a.off = !on } self.save_state(); self.renew_shield() }
            // Taken out by hand: it isn't put back, and the built-in one takes over.
            None => { self.state.ublock.retain(|_, a| a.id != id); self.save_state(); settings::put(K::BLOCKER, settings::Val::S("builtin".into())); self.save_settings(); self.changed(K::BLOCKER) }
        }
    }
}
