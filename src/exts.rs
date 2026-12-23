//! Extensions on the toolbar: what Chromium has in a profile, and what each one's manifest offers.
//!
//! A manifest is somebody else's text. Nothing it names is read or shown from outside its own folder.

use crate::app::{extensions_in, post, App};
use crate::settings::{b, K};
use crate::{crx, draw, ubo, web};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Profile7;
use webview2_com::ProfileGetBrowserExtensionsCompletedHandler;
use windows::core::Interface;

pub struct Ext {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// Pages inside the extension, as its addresses end. Empty when it has none.
    pub popup: String,
    pub options: String,
    pub icon: Option<Rc<draw::Bitmap>>,
}

/// A path a manifest names, kept inside the extension, and the same as an address ends, `?` and `#` included.
fn inside(text: &str) -> Option<(PathBuf, String)> {
    let at = text.find(['?', '#']).unwrap_or(text.len());
    let path = text[..at].trim_start_matches('/');
    Some((crx::safe(path)?, format!("{path}{}", &text[at..])))
}

/// The popup, the options page and the icon's file, each only if the manifest names one that stays inside.
pub fn manifest(dir: &Path) -> (String, String, Option<PathBuf>) {
    let Some(m) = crx::read_json(&dir.join("manifest.json")) else { return Default::default() };
    let at = |v: Option<&Value>| v.and_then(Value::as_str).and_then(inside);
    let action = ["action", "browser_action", "page_action"].iter().find_map(|k| m.get(*k));
    let popup = at(action.and_then(|a| a.get("default_popup"))).map(|p| p.1).unwrap_or_default();
    let options = at(m.get("options_ui").and_then(|o| o.get("page")).or(m.get("options_page"))).map(|p| p.1).unwrap_or_default();
    let icon = [action.and_then(|a| a.get("default_icon")), m.get("icons")].into_iter().flatten().find_map(|v| match v {
        Value::String(s) => inside(s),
        // The smallest that is sharp at twice the size it is drawn, or else the largest there is.
        Value::Object(o) => {
            let mut sizes: Vec<(u32, &str)> = o.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?))).collect();
            sizes.sort();
            sizes.iter().find(|s| s.0 >= 32).or(sizes.last()).and_then(|s| inside(s.1))
        }
        _ => None,
    });
    (popup, options, icon.map(|p| dir.join(p.0)))
}

/// None for what Windows can't read, such as SVG: a letter stands in for it.
fn picture(dir: &Path, file: &Path) -> Option<Rc<draw::Bitmap>> {
    // A link in the folder could lead out of it.
    let (dir, file) = (dir.canonicalize().ok()?, file.canonicalize().ok()?);
    if !file.starts_with(&dir) || file.metadata().ok()?.len() > 1 << 20 { return None; }
    draw::Bitmap::decode(&std::fs::read(file).ok()?, 64).map(Rc::new)
}

impl App {
    /// Where an extension was loaded from, if that is known.
    fn ext_dir(&self, id: &str) -> Option<PathBuf> {
        if let Some(d) = self.state.ext_dirs.get(id) { return Some(d.into()); }
        if !id.bytes().all(|c| c.is_ascii_lowercase()) { return None; }
        let own = self.data.join("extensions").join(id);
        if own.is_dir() { return Some(own); }
        let name = self.state.ublock_ids.get(id)?;
        [&ubo::ORIGINAL, &ubo::LITE].into_iter().find(|c| c.name == name).map(|c| self.data.join("ublock").join(c.dir_name))
    }
    /// A page of this profile that extensions run in.
    fn ext_page(&self, profile: &str) -> Option<u32> {
        self.tabs.values().filter(|t| t.view.as_ref().is_some_and(|v| !v.bare)).map(|t| t.id).find(|t| self.profile_of(*t) == profile)
    }
    /// Asks Chromium what is in a profile. The toolbar shows it when the answer is in.
    pub fn exts_refresh(&mut self, profile: &str) {
        let Some(p) = self.ext_page(profile).and_then(|t| self.view(t)?.profile()?.cast::<ICoreWebView2Profile7>().ok()) else { return };
        self.exts.entry(profile.to_string()).or_default();
        let who = profile.to_string();
        let _ = unsafe { p.GetBrowserExtensions(&ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_, list| {
            let Some(list) = list else { return Ok(()) };
            let rows: Vec<_> = extensions_in(&list).iter().map(|e| (web::text(|p| e.Id(p)), web::text(|p| e.Name(p)), web::flag(|p| e.IsEnabled(p)))).collect();
            post(move |a| a.exts_found(who, rows));
            Ok(())
        }))) };
    }
    fn exts_found(&mut self, profile: String, rows: Vec<(String, String, bool)>) {
        // Chromium lists its own parts too, such as its PDF viewer: only what was put in from a folder has a place here.
        let list = rows.into_iter().filter(|r| r.1 != "Rusearch Shield").filter_map(|(id, name, enabled)| {
            let dir = self.ext_dir(&id)?;
            let (popup, options, icon) = manifest(&dir);
            Some(Ext { icon: icon.and_then(|f| picture(&dir, &f)), id, name, enabled, popup, options })
        }).collect::<Vec<_>>();
        trace!("extensions: {:?}", list.iter().map(|e| (&e.name, e.enabled, &e.popup, e.icon.is_some())).collect::<Vec<_>>());
        self.exts.insert(profile, list);
        if !self.from_page { for v in self.tabs.values().filter(|t| web::own(&t.url).is_some_and(|n| n.starts_with("extensions"))).filter_map(|t| t.view.as_ref()) { v.send("{\"push\":\"extensions\"}") } }
        for h in self.wins.iter().map(|w| w.id).collect::<Vec<_>>() { self.place(h); self.repaint(h) }
    }
    /// What a window's toolbar has to offer. None in a private tab and in a page's own small window.
    pub fn exts_of(&self, h: isize) -> Option<&[Ext]> {
        let t = self.tabs.get(&self.active(h)?)?;
        if t.private || !b(K::EXTENSIONS) || self.win(h)?.popup { return None; }
        Some(self.exts.get(&self.profile_of(t.id)).map_or(&[], |v| v))
    }
    /// Its popup under its icon; without one its options, and without those the page that lists it.
    pub fn ext_run(&mut self, h: isize, id: &str) {
        let Some(t) = self.active(h) else { return };
        let Some(e) = self.exts_of(h).and_then(|e| e.iter().find(|e| e.id == id && e.enabled)) else { return };
        let page = |p: &str| format!("chrome-extension://{id}/{p}");
        if !e.popup.is_empty() { let (url, ubo) = (page(&e.popup), e.name == ubo::ORIGINAL.name); return self.popup_open(h, t, id.to_string(), url, ubo); }
        if !e.options.is_empty() { let u = page(&e.options); self.open_from(t, &u, true); return; }
        self.internal("extensions")
    }
    pub fn ext_remove(&mut self, h: isize, id: String) {
        let Some(t) = self.active(h).map(|t| self.profile_of(t)).and_then(|p| self.ext_page(&p)) else { return };
        crate::pages::extensions(self, t, Value::Null, &json!({"do": "extensions.remove", "item": id}));
    }
    /// No other profile has it, as far as is known: one that wasn't looked at since the start may.
    pub fn ext_only_in(&self, tab: u32, id: &str) -> bool {
        let own = self.profile_of(tab);
        self.spaces.iter().filter(|s| s.profile != own).all(|s| self.exts.get(&s.profile).is_some_and(|l| l.iter().all(|e| e.id != id)))
    }
    /// One was put in, switched or taken out, from a page of this tab's profile.
    pub fn exts_changed(&mut self, tab: u32, gone: Option<&str>) {
        if let Some(id) = gone {
            // Where it is stays known: another profile may have it too.
            self.state.ext_hidden.remove(id);
            self.save_state();
            if self.popup.as_ref().is_some_and(|p| p.ext == id) { self.popup_close() }
        }
        let p = self.profile_of(tab);
        self.exts_refresh(&p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(name: &str, m: Value) -> (String, String, Option<String>) {
        let d = std::env::temp_dir().join(format!("rusearch-exts-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("manifest.json"), m.to_string()).unwrap();
        let (p, o, i) = manifest(&d);
        std::fs::remove_dir_all(&d).unwrap();
        (p, o, i.map(|i| i.strip_prefix(&d).unwrap().to_string_lossy().replace('\\', "/")))
    }

    #[test]
    fn reads_what_a_manifest_offers() {
        for k in ["action", "browser_action", "page_action"] {
            assert_eq!(read("kind", json!({k: {"default_popup": "ui/popup.html?a=1#b"}})).0, "ui/popup.html?a=1#b");
        }
        assert_eq!(read("opt1", json!({"options_ui": {"page": "o.html"}})).1, "o.html");
        assert_eq!(read("opt2", json!({"options_page": "/o.html"})).1, "o.html");
        assert_eq!(read("map", json!({"icons": {"16": "a.png", "128": "c.png", "48": "b.png"}})).2.unwrap(), "b.png");
        assert_eq!(read("small", json!({"icons": {"16": "a.png", "19": "b.png"}})).2.unwrap(), "b.png");
        assert_eq!(read("text", json!({"action": {"default_icon": "img/i.png"}, "icons": {"48": "b.png"}})).2.unwrap(), "img/i.png");
        assert_eq!(read("none", json!({})), Default::default());
    }

    #[test]
    fn nothing_leaves_the_folder() {
        for bad in ["../x.html", "a/../../x.html", "C:\\x.html", "c:/x.html", "\\\\host\\x.html", "a\\..\\x.html", ""] {
            assert_eq!(read("bad", json!({"action": {"default_popup": bad, "default_icon": bad}, "options_page": bad, "icons": {"48": bad}})), Default::default(), "{bad}");
        }
        // From the top of the extension, which is where a bare name starts too.
        assert_eq!(read("top", json!({"action": {"default_popup": "//popup.html", "default_icon": {"32": "/i.png"}}})), ("popup.html".into(), String::new(), Some("i.png".into())));
    }
}
