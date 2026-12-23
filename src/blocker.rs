//! Keeps uBlock Origin in every profile, or out of it, as the settings say.
//!
//! The built-in blocker covers the first pages while uBlock Origin is unpacked
//! and reads its lists, and goes on if Chromium won't have it.

use crate::app::{extensions_in, post, post_remote, App};
use crate::settings::{self, b, is, K};
use crate::{ubo, web};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::Interface;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Added { pub id: String, pub name: String, pub version: String, pub off: bool }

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
        self.ublock_seen.clear();
        self.ublock_failed.clear();
        self.ublock_tries.clear();
        for t in self.tabs.values().filter(|t| t.view.is_some()).map(|t| t.id).collect::<Vec<_>>() { self.ublock_check(t) }
    }
    /// Once a session for each profile, and again when the settings change.
    pub fn ublock_check(&mut self, t: u32) {
        let Some(v) = self.view(t).filter(|v| !v.soft) else { return };
        let Some(p) = v.profile().and_then(|p| p.cast::<ICoreWebView2Profile7>().ok()) else { return };
        let name = self.profile_of(t);
        let want = self.ublock_want();
        if want.is_none() && !self.state.ublock.contains_key(&name) { return; }
        if !self.ublock_seen.insert(name.clone()) { return; }
        let who = name.clone();
        let r = unsafe { p.GetBrowserExtensions(&ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_, list| {
            let Some(list) = list else { post(move |a| a.ublock_later(who)); return Ok(()) };
            let all: Vec<_> = extensions_in(&list).into_iter().map(|e| (web::text(|p| e.Id(p)), web::flag(|p| e.IsEnabled(p)), e)).collect();
            post(move |a| a.ublock_found(t, who, all));
            Ok(())
        }))) };
        if r.is_err() { self.ublock_later(name) }
    }
    fn ublock_found(&mut self, t: u32, profile: String, all: Vec<(String, bool, ICoreWebView2BrowserExtension)>) {
        let want = self.ublock_want();
        let have = self.state.ublock.get(&profile).cloned();
        let it = have.as_ref().and_then(|h| all.into_iter().find(|(id, ..)| *id == h.id));
        if let (Some(h), Some(w), Some((_, on, _))) = (&have, want, &it) {
            // Right as it is, or turned off by hand.
            if h.name == w.name && h.version == w.version && (*on || h.off) { return; }
            // In, but not allowed to run: this Chromium has given up on it.
            if h.name == w.name && h.version == w.version && w.name == ubo::ORIGINAL.name { let _ = ubo::refused(&self.ublock_root(), major()); }
        }
        // An update of the same one goes over it, which keeps what was set up in it.
        let next = self.ublock_want();
        if let Some((_, _, e)) = it.filter(|_| next.is_none_or(|w| have.as_ref().is_none_or(|h| h.name != w.name))) {
            unsafe { let _ = e.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(|_| Ok(())))); }
        }
        if have.is_some() && next.is_none_or(|w| have.as_ref().is_some_and(|h| h.name != w.name)) { self.state.ublock.remove(&profile); self.save_state(); self.renew_shield(); }
        if next.is_some() { self.ublock_add(t, profile) }
    }
    /// Something it needs wasn't there: a page, or files another program held. The next page
    /// asks again, and so does this, a few times.
    fn ublock_later(&mut self, profile: String) {
        self.ublock_seen.remove(&profile);
        let n = self.ublock_tries.entry(profile.clone()).or_default();
        if *n >= 5 { return; }
        *n += 1;
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(3));
            post_remote(move |a| a.ublock_recheck(&profile));
        });
    }
    fn ublock_recheck(&mut self, profile: &str) {
        let live = self.tabs.values().filter(|t| t.view.as_ref().is_some_and(|v| !v.soft)).map(|t| t.id).find(|t| self.profile_of(*t) == profile);
        if let Some(t) = live { self.ublock_check(t) }
    }
    fn ublock_add(&mut self, t: u32, profile: String) {
        let Some(w) = self.ublock_want() else { return };
        let (root, major) = (self.ublock_root(), major());
        std::thread::spawn(move || {
            let dir = ubo::install(&root, major).ok().flatten();
            post_remote(move |a| match dir { Some(d) => a.ublock_load(t, profile, w, d), None => a.ublock_later(profile) });
        });
    }
    fn ublock_load(&mut self, t: u32, profile: String, w: &'static ubo::Choice, dir: PathBuf) {
        // The page that asked may have gone meanwhile.
        let live = self.tabs.values().filter(|x| x.view.as_ref().is_some_and(|v| !v.soft)).map(|x| x.id).find(|x| *x == t || self.profile_of(*x) == profile);
        let Some(p) = live.and_then(|t| self.view(t)).and_then(|v| v.profile()).and_then(|p| p.cast::<ICoreWebView2Profile7>().ok()) else { return self.ublock_later(profile) };
        let who = profile.clone();
        let r = unsafe { p.AddBrowserExtension(&web::h(&dir.to_string_lossy()), &ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |r, e| {
            let got = r.ok().and(e).map(|e| (web::text(|p| e.Id(p)), web::flag(|p| e.IsEnabled(p)), e));
            post(move |a| a.ublock_added(t, who, w, got));
            Ok(())
        }))) };
        if r.is_err() { self.ublock_added(t, profile, w, None) }
    }
    fn ublock_added(&mut self, t: u32, profile: String, w: &'static ubo::Choice, got: Option<(String, bool, ICoreWebView2BrowserExtension)>) {
        match got {
            Some((id, true, _)) => {
                self.ublock_failed.remove(&profile);
                self.ublock_tries.remove(&profile);
                self.state.ublock.insert(profile.clone(), Added { id, name: w.name.into(), version: w.version.into(), off: false });
                self.save_state();
                self.renew_shield();
                // Turned off while it was going in.
                if self.ublock_want().is_none_or(|n| n.name != w.name) { self.ublock_seen.remove(&profile); self.ublock_recheck(&profile) }
            }
            got => {
                if let Some((_, _, e)) = got { unsafe { let _ = e.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(|_| Ok(())))); } }
                // Asked for twice, and the other one went in.
                if self.state.ublock.get(&profile).is_some_and(|a| a.name == w.name) { return; }
                // Once may be bad timing, such as another copy going in or out. Only twice is a no.
                if self.ublock_failed.insert(profile.clone()) {
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(2));
                        post_remote(move |a| a.ublock_add(t, profile));
                    });
                    return;
                }
                self.ublock_failed.remove(&profile);
                if w.name == ubo::ORIGINAL.name && ubo::refused(&self.ublock_root(), major()).is_ok() && self.ublock_want().is_some_and(|n| n.name != w.name) { self.ublock_add(t, profile) }
            }
        }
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
