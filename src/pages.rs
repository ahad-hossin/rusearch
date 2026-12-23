//! What our own pages (search://settings and the rest) are served, and may ask.

use crate::app::{self, post, with, App};
use crate::settings::{self, K};
use crate::web::{self, h};
use crate::{address, bookmarks, crx, keys, net, store, win};
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::result::Result;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::Interface;

pub fn file(path: &str) -> (i32, &'static str, &'static [u8]) {
    match path {
        "app.css" => (200, "text/css; charset=utf-8", include_bytes!("../assets/pages/app.css")),
        "app.js" => (200, "text/javascript; charset=utf-8", include_bytes!("../assets/pages/app.js")),
        "settings" | "history" | "bookmarks" | "downloads" | "extensions" | "sites" => (200, "text/html; charset=utf-8", include_bytes!("../assets/pages/shell.html")),
        _ => (404, "text/plain", b"Nothing here"),
    }
}

type Answer = Result<Value, String>;

fn reply(tab: u32, id: Value, r: Answer) {
    let m = match r { Ok(v) => json!({"id": id, "ok": v}), Err(e) => json!({"id": id, "error": e}) };
    post(move |a| if let Some(v) = a.view(tab) { if web::own(&v.url()).is_some() { v.send(&m.to_string()) } });
}
fn t<'a>(m: &'a Value, k: &str) -> &'a str { m[k].as_str().unwrap_or("") }
/// Turns the settings file's text into settings and keys. Nothing changes if it can't be read.
fn load_text(a: &mut App, text: &str) -> Result<(), String> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("Not valid JSON: {e}"))?;
    let Value::Object(mut m) = v else { return Err("Settings are a list of names and values between { and }".into()) };
    let sc = m.remove("shortcuts");
    let mut bad: Vec<String> = m.iter().filter_map(|(k, v)| match settings::find(k) { Some(id) => settings::check(id, v).err(), None => Some(format!("{k}: no such setting")) }).collect();
    if sc.as_ref().is_some_and(|s| !s.is_object()) { bad.push("shortcuts: names and keys between { and }".into()) }
    if !bad.is_empty() { return Err(bad.join("\n")); }
    for k in settings::KEYS { settings::reset(*k); }
    settings::load(&m);
    keys::load(&sc.and_then(|s| s.as_object().cloned()).unwrap_or_default());
    a.save_settings();
    a.all_changed();
    Ok(())
}
fn text_of() -> String {
    let mut m: Map<String, Value> = settings::dump();
    let k = keys::dump();
    if !k.is_empty() { m.insert("shortcuts".into(), k.into()); }
    serde_json::to_string_pretty(&m).unwrap_or_default()
}
fn everything(a: &App) -> Value {
    let live = a.tabs.values().filter(|t| t.view.is_some()).count();
    let (mb, by) = memory();
    json!({ "notes": notes(a), "settings": settings::schema(), "keys": keys::schema(), "restart": a.needs_restart, "version": env!("CARGO_PKG_VERSION"), "engine": format!("Chromium {}", web::version()),
        "about": { "tabs": a.tabs.len(), "live": live, "memoryMB": mb, "memoryBy": by } })
}
/// What there is to say about a setting as things are.
fn notes(a: &App) -> Value {
    let mut m = Map::new();
    if let Some(p) = crate::dns::problem() { m.insert("dns.with".into(), p.into()); }
    if settings::b(K::SHIELD) && !settings::is(K::BLOCKER, "builtin") {
        let on = a.state.ublock.values().find(|u| !u.off);
        let s = match on {
            Some(u) => format!("Running: {} {}", u.name, u.version),
            None if !settings::b(K::EXTENSIONS) => "Extensions are off, so Rusearch's own blocker is doing it".into(),
            None => "uBlock Origin isn't running, so Rusearch's own blocker is doing it".into(),
        };
        m.insert("shield.engine".into(), s.into());
    }
    m.into()
}
/// What Chromium calls a kind of process, in the word the page knows.
fn kind(k: COREWEBVIEW2_PROCESS_KIND) -> &'static str {
    match k { COREWEBVIEW2_PROCESS_KIND_BROWSER => "browser", COREWEBVIEW2_PROCESS_KIND_GPU => "gpu", COREWEBVIEW2_PROCESS_KIND_RENDERER => "renderer", COREWEBVIEW2_PROCESS_KIND_UTILITY => "utility", _ => "other" }
}
/// Bytes of each process added up by kind, in MB, in the order the page shows them. A kind with no process is left out.
fn by_kind(rows: &[(&str, u64)]) -> Vec<Value> {
    ["own", "browser", "gpu", "renderer", "utility", "other"].iter().filter_map(|k| {
        let of: Vec<u64> = rows.iter().filter(|r| r.0 == *k).map(|r| r.1).collect();
        (!of.is_empty()).then(|| json!({"kind": k, "mb": of.iter().sum::<u64>() >> 20, "n": of.len()}))
    }).collect()
}
/// Private memory of this process and every Chromium process it runs, in MB: all of it, then by kind of process.
pub fn memory() -> (u64, Vec<Value>) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::ProcessStatus::*;
    use windows::Win32::System::Threading::*;
    let mut ids = vec![(std::process::id(), "own")];
    unsafe {
        if let Some(Ok(e)) = web::env().map(|e| e.cast::<ICoreWebView2Environment8>()) {
            if let Ok(l) = e.GetProcessInfos() {
                let mut n = 0;
                let _ = l.Count(&mut n);
                for i in 0..n { if let Ok(p) = l.GetValueAtIndex(i) {
                    let mut id = 0;
                    // A kind that can't be read starts as Chromium's own, which it may not be.
                    let mut k = COREWEBVIEW2_PROCESS_KIND::default();
                    if p.ProcessId(&mut id).is_ok() { ids.push((id as u32, if p.Kind(&mut k).is_ok() { kind(k) } else { "other" })) }
                } }
            }
        }
        let rows: Vec<(&str, u64)> = ids.iter().filter_map(|(id, k)| {
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, *id).ok()?;
            let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
            let ok = GetProcessMemoryInfo(p, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32).is_ok();
            let _ = CloseHandle(p);
            // Wine leaves the private figure empty.
            ok.then_some((*k, if c.PrivateUsage > 0 { c.PrivateUsage } else { c.WorkingSetSize } as u64))
        }).collect();
        (rows.iter().map(|r| r.1).sum::<u64>() >> 20, by_kind(&rows))
    }
}

/// A message from one of our pages. Runs with the app free, so dialogs can open.
pub fn message(tab: u32, text: &str) {
    let Ok(m) = serde_json::from_str::<Value>(text) else { return };
    let id = m["id"].clone();
    let verb = t(&m, "do").to_string();
    let Some(hwnd) = with(|a| a.tabs.get(&tab).map(|t| t.win)).flatten() else { return };
    match verb.as_str() {
        "pick" => {
            let p = win::pick(hwnd, m["folder"].as_bool().unwrap_or(false), None).unwrap_or_default();
            reply(tab, id, Ok(json!(p)));
        }
        "settings.export" => reply(tab, id, match win::save_as(hwnd, "Rusearch settings.json") {
            Some(p) => std::fs::write(&p, text_of()).map(|_| json!({"path": p})).map_err(|e| e.to_string()),
            None => Ok(json!({"path": ""})),
        }),
        "settings.import" => {
            let r = match win::pick(hwnd, false, Some(("Settings", "*.json"))) {
                Some(p) => std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|x| with(|a| load_text(a, &x)).unwrap_or(Err("Busy, try again".into()))),
                None => Ok(()),
            };
            reply(tab, id, r.map(|_| with(|a| everything(a)).unwrap_or_default()));
        }
        "bookmarks.importFile" => reply(tab, id, match win::pick(hwnd, false, Some(("Bookmarks", "*.html;*.htm"))) {
            Some(p) => std::fs::read(p).map_err(|e| e.to_string()).map(|x| with(|a| { let n = a.own_of_mut(tab).bookmarks.import_html(&String::from_utf8_lossy(&x)); a.marks_changed(); json!({"added": n}) }).unwrap_or_default()),
            None => Ok(json!({"added": 0})),
        }),
        "bookmarks.export" => {
            let html = with(|a| a.own_of_mut(tab).bookmarks.export_html()).unwrap_or_default();
            reply(tab, id, match win::save_as(hwnd, "Bookmarks.html") { Some(p) => std::fs::write(&p, html).map(|_| json!({"path": p})).map_err(|e| e.to_string()), None => Ok(json!({"path": ""})) });
        }
        "extensions.addFolder" => match win::pick(hwnd, true, None) {
            Some(p) => add_extension(tab, id, PathBuf::from(p)),
            None => reply(tab, id, Ok(json!({}))),
        },
        "extensions.add" => post(move |a| from_store(a, tab, id, t(&m, "text"))),
        "extensions.list" | "extensions.enable" | "extensions.remove" => post(move |a| extensions(a, tab, id, &m)),
        "clear" => post(move |a| clear(a, tab, id, &m)),
        "default.browser" => reply(tab, id, become_default().map(|_| json!({})).map_err(|e| e.message())),
        "restart" => { reply(tab, id, Ok(json!({}))); post(|a| { app::restart(); a.quit() }) }
        _ => post(move |a| { a.from_page = true; let r = answer(a, tab, &verb, &m); a.from_page = false; reply(tab, id, r) }),
    }
}

fn answer(a: &mut App, tab: u32, verb: &str, m: &Value) -> Answer {
    let url = t(m, "url");
    Ok(match verb {
        "settings.get" => {
            let mut v = everything(a);
            // Clearing is for the profile the page is in, which it says when there are several.
            if a.spaces.len() > 1 { v["profile"] = json!(a.tabs.get(&tab).and_then(|t| a.spaces.iter().find(|s| s.id == t.space)).map(|s| s.name.clone())) }
            v
        }
        "settings.set" => {
            let k = settings::find(t(m, "key")).ok_or("No such setting")?;
            if settings::set(k, &m["value"])? { a.save_settings(); a.changed(k); }
            json!({"restart": a.needs_restart, "notes": notes(a)})
        }
        "settings.reset" => {
            if m["all"].as_bool() == Some(true) { for k in settings::KEYS { settings::reset(*k); } keys::reset_all(); a.save_settings(); a.all_changed() }
            else { let k = settings::find(t(m, "key")).ok_or("No such setting")?; if settings::reset(k) { a.save_settings(); a.changed(k) } }
            everything(a)
        }
        "settings.raw" => json!({"text": text_of()}),
        "settings.setRaw" => { load_text(a, t(m, "text"))?; everything(a) }
        "keys.set" => { keys::assign(t(m, "cmd"), t(m, "key"))?; a.save_settings(); json!({}) }
        "keys.reset" => { keys::reset_all(); a.save_settings(); everything(a) }
        "keys.record" => { web::RECORDING.set(if m["on"].as_bool() == Some(true) { tab } else { 0 }); json!({}) }
        "open" => { if !address::is_http(url) && !url.starts_with("file:") { return Err("Not an address".into()); } a.open_from(tab, url, m["front"].as_bool().unwrap_or(true)); json!({}) }
        "history.list" => {
            let skip = m["skip"].as_u64().unwrap_or(0) as usize;
            let mut rows = a.own_of_mut(tab).history.search(t(m, "q"), 101, skip);
            let more = rows.len() > 100;
            rows.truncate(100);
            json!({"rows": rows.iter().map(|e| json!({"url": e.url, "title": e.title, "last": e.last, "visits": e.visits})).collect::<Vec<_>>(), "more": more})
        }
        "history.remove" => { a.own_of_mut(tab).history.remove(url); a.refresh_top(); json!({}) }
        "bookmarks.list" => json!({"rows": a.own_of_mut(tab).bookmarks.list.iter().map(|b| json!({"url": b.url, "title": b.title, "folder": b.folder, "added": b.added})).collect::<Vec<_>>()}),
        "bookmarks.save" => {
            let to = address::url_from(url).ok_or("That isn't an address")?;
            let (title, folder) = (t(m, "title"), t(m, "folder"));
            let ok = match m["old"].as_str() { Some(old) => a.own_of_mut(tab).bookmarks.update(old, &to, title, folder), None => a.own_of_mut(tab).bookmarks.add(&to, title, folder, app::now()) };
            if !ok { return Err("That address is bookmarked already".into()); }
            a.marks_changed();
            json!({})
        }
        "bookmarks.remove" => { a.own_of_mut(tab).bookmarks.remove(url); a.marks_changed(); json!({}) }
        "bookmarks.browsers" => json!({"rows": bookmarks::installed_browsers().iter().enumerate().map(|(i, (n, _))| json!({"name": n, "index": i})).collect::<Vec<_>>()}),
        "bookmarks.importBrowser" => {
            let (_, p) = bookmarks::installed_browsers().into_iter().nth(m["index"].as_u64().unwrap_or(u64::MAX) as usize).ok_or("That browser isn't there any more")?;
            let n = a.own_of_mut(tab).bookmarks.import_chromium(&std::fs::read(p).map_err(|e| e.to_string())?);
            a.marks_changed();
            json!({"added": n})
        }
        "downloads.list" => json!({"rows": a.downloads.rows()}),
        "downloads.do" => { a.download_do(m["item"].as_u64().unwrap_or(0) as u32, t(m, "what"))?; json!({}) }
        "downloads.clear" => { a.downloads.clear(); json!({}) }
        "sites.list" => json!({"rows": a.sites.map.iter().map(|(k, s)| json!({"site": k, "hide": s.hide, "css": s.css, "js": s.js, "zoom": s.zoom, "dark": s.dark})).collect::<Vec<_>>()}),
        "sites.save" => {
            let typed = t(m, "site");
            let site = address::url_from(typed).and_then(|u| address::site(&u)).ok_or("That isn't a site")?;
            let hide: Vec<String> = m["hide"].as_array().map(|x| x.iter().filter_map(|x| x.as_str()).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
            let (css, js) = (t(m, "css").to_string(), t(m, "js").to_string());
            let zoom = m["zoom"].as_u64().map(|z| z.clamp(25, 500) as u16);
            let dark = m["dark"].as_bool();
            a.sites.edit(&site, |s| { s.hide = hide; s.css = css; s.js = js; s.zoom = zoom; s.dark = dark });
            a.renew_scripts();
            json!({})
        }
        "sites.remove" => { a.sites.edit(t(m, "site"), |s| *s = Default::default()); a.renew_scripts(); json!({}) }
        _ => return Err(format!("{verb}: not something Rusearch does")),
    })
}

fn clear(a: &mut App, tab: u32, id: Value, m: &Value) {
    let what: Vec<&str> = m["what"].as_array().map(|x| x.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    let since = match t(m, "since") { "hour" => Some(3600), "day" => Some(86400), "week" => Some(7 * 86400), "all" => None, _ => return reply(tab, id, Err("Since when?".into())) }.map(|s| app::now().saturating_sub(s));
    // This profile's only: the others have their own, and their own page to clear it from.
    // Asked a moment ago by a tab that has gone since: there is no saying whose it would clear.
    if !a.tabs.contains_key(&tab) { return; }
    let key = a.key_of(tab);
    if what.contains(&"history") {
        a.own_of_mut(tab).history.clear(since);
        a.refresh_top();
        if since.is_none() { a.forget_closed(&key) }
    }
    if what.contains(&"downloads") { match since { Some(s) => { a.downloads.list.retain(|x| x.when < s || x.state == "running" || x.state == "paused"); a.downloads.save() } None => a.downloads.clear() } }
    // One page of a profile is enough to reach all its data.
    let profile = a.profile_of(tab);
    let live: Vec<u32> = a.live_profiles().into_iter().filter(|t| a.profile_of(*t) == profile).collect();
    let left = std::rc::Rc::new(std::cell::Cell::new(live.len()));
    let mut asked = 0;
    for p in &live {
        let (left, id) = (left.clone(), id.clone());
        if a.clear_chromium(*p, &what, since, move |_| { left.set(left.get().saturating_sub(1)); if left.get() == 0 { reply(tab, id, Ok(json!({}))) } }) { asked += 1 }
    }
    if asked < live.len() { left.set(left.get() - (live.len() - asked)); if asked == 0 { reply(tab, id, Err("Chromium couldn't clear it".into())) } }
}

// ---- extensions

fn profile7(a: &App, tab: u32) -> Option<ICoreWebView2Profile7> { a.view(tab)?.profile()?.cast().ok() }
const NO: &str = "Extensions are off, or this Chromium is too old for them";

fn from_store(a: &mut App, tab: u32, id: Value, text: &str) {
    let Some(x) = crx::store_id(text) else { return reply(tab, id, Err("Paste a Chrome Web Store link".into())) };
    if profile7(a, tab).is_none() { return reply(tab, id, Err(NO.into())); }
    let v = web::version();
    let v = v.split(' ').next().unwrap_or("").to_string();
    let url = if text.contains("microsoftedge.microsoft.com") { crx::edge_url(&x, &v) } else { crx::download_url(&x, &v) };
    let dest = store::dir().join("extensions").join(&x);
    net::get_async(url, 200 << 20, 60_000, move |r| {
        let r = r.and_then(|b| crx::unpack(&b, &x, &dest));
        app::post_remote(move |_| match r { Ok(_) => add_extension(tab, id, dest), Err(e) => reply(tab, id, Err(e)) });
    });
}
fn add_extension(tab: u32, id: Value, dir: PathBuf) {
    if !dir.join("manifest.json").is_file() { return reply(tab, id, Err("That folder has no manifest.json".into())); }
    post(move |a| {
        let Some(p) = profile7(a, tab) else { return reply(tab, id, Err(NO.into())) };
        let (back, from) = (id.clone(), dir.to_string_lossy().into_owned());
        let r = unsafe { p.AddBrowserExtension(&h(&dir.to_string_lossy()), &ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |r, e| {
            // Chromium keeps no word of the folder, and the toolbar needs its manifest.
            if let (Ok(()), Some(e)) = (&r, e) { let id = web::text(|p| e.Id(p)); post(move |a| { a.state.ext_dirs.insert(id, from); a.save_state(); a.exts_changed(tab, None) }) }
            reply(tab, back, r.map(|_| json!({})).map_err(|e| format!("Chromium refused it: {}", e.message())));
            Ok(())
        }))) };
        if let Err(e) = r { reply(tab, id, Err(e.message())) }
    });
}
pub(crate) fn extensions(a: &mut App, tab: u32, id: Value, m: &Value) {
    let verb = t(m, "do").to_string();
    let Some(p) = profile7(a, tab).filter(|_| settings::b(K::EXTENSIONS)) else {
        return reply(tab, id, if verb == "extensions.list" { Ok(json!({"rows": [], "possible": false})) } else { Err(NO.into()) });
    };
    let (item, on, back) = (t(m, "item").to_string(), m["on"].as_bool().unwrap_or(false), id.clone());
    let r = unsafe { p.GetBrowserExtensions(&ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_, list| {
        let Some(list) = list else { reply(tab, back.clone(), Err("Chromium didn't answer".into())); return Ok(()) };
        let all = app::extensions_in(&list);
        if verb == "extensions.list" {
            let rows: Vec<Value> = all.iter().map(|e| json!({"id": web::text(|p| e.Id(p)), "name": web::text(|p| e.Name(p)), "enabled": web::flag(|p| e.IsEnabled(p))})).filter(|r| r["name"] != "Rusearch Shield").collect();
            reply(tab, back.clone(), Ok(json!({"rows": rows, "possible": true})));
            return Ok(());
        }
        let Some(e) = all.into_iter().find(|e| web::text(|p| e.Id(p)) == item) else { reply(tab, back.clone(), Err("It isn't installed any more".into())); return Ok(()) };
        let b2 = back.clone();
        if verb == "extensions.remove" {
            let gone = item.clone();
            e.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(move |r| {
                // Only what we unpacked; a folder you loaded yourself is yours.
                if r.is_ok() { post(move |a| {
                    if gone.len() == 32 && gone.bytes().all(|c| c.is_ascii_lowercase()) && a.ext_only_in(tab, &gone) { let _ = std::fs::remove_dir_all(store::dir().join("extensions").join(&gone)); }
                    a.extension_changed(&gone, None);
                    a.exts_changed(tab, Some(&gone))
                }) }
                reply(tab, b2, r.map(|_| json!({})).map_err(|e| e.message()));
                Ok(())
            })))
        } else {
            let it = item.clone();
            e.Enable(on, &BrowserExtensionEnableCompletedHandler::create(Box::new(move |r| { if r.is_ok() { post(move |a| { a.extension_changed(&it, Some(on)); a.exts_changed(tab, None) }) } reply(tab, b2, r.map(|_| json!({})).map_err(|e| e.message())); Ok(()) })))
        }
    }))) };
    if let Err(e) = r { reply(tab, id, Err(e.message())) }
}

// ---- the default browser

/// Lists Rusearch among Windows' browsers, for this user only, and opens the page where one is chosen.
fn become_default() -> windows::core::Result<()> {
    let exe = std::env::current_exe().unwrap_or_default();
    let exe = exe.to_string_lossy();
    let open = format!("\"{exe}\" \"%1\"");
    let icon = format!("{exe},0");
    let base = r"Software\Clients\StartMenuInternet\Rusearch";
    let caps = format!(r"{base}\Capabilities");
    let mut rows: Vec<(String, &str, String)> = vec![
        (r"Software\Classes\RusearchHTML".into(), "", "Rusearch Document".into()),
        (r"Software\Classes\RusearchHTML".into(), "URL Protocol", String::new()),
        (r"Software\Classes\RusearchHTML\DefaultIcon".into(), "", icon.clone()),
        (r"Software\Classes\RusearchHTML\shell\open\command".into(), "", open),
        (base.into(), "", "Rusearch".into()),
        (format!(r"{base}\DefaultIcon"), "", icon.clone()),
        (format!(r"{base}\shell\open\command"), "", format!("\"{exe}\"")),
        (caps.clone(), "ApplicationName", "Rusearch".into()),
        (caps.clone(), "ApplicationDescription", "A small, fast, quiet web browser".into()),
        (caps.clone(), "ApplicationIcon", icon),
        (r"Software\RegisteredApplications".into(), "Rusearch", caps.clone()),
    ];
    for s in ["http", "https"] { rows.push((format!(r"{caps}\URLAssociations"), s, "RusearchHTML".into())) }
    for s in [".htm", ".html", ".pdf", ".svg", ".xhtml"] { rows.push((format!(r"{caps}\FileAssociations"), s, "RusearchHTML".into())) }
    for (key, name, v) in rows { win::write_user_key(&key, name, &v)?; }
    win::open_outside("ms-settings:defaultapps?registeredAppUser=Rusearch");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_by_kind() {
        assert_eq!(kind(COREWEBVIEW2_PROCESS_KIND_GPU), "gpu");
        assert_eq!(kind(COREWEBVIEW2_PROCESS_KIND_SANDBOX_HELPER), "other");
        assert_eq!(json!(by_kind(&[("own", 10 << 20), ("renderer", 3 << 20), ("renderer", 5 << 20)])), json!([{"kind": "own", "mb": 10, "n": 1}, {"kind": "renderer", "mb": 8, "n": 2}]), "in a fixed order, and none that are empty");
    }
}
