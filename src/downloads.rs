//! Files coming in, and the list of those that have.

use crate::app::{self, post, App};
use crate::settings::{b, i, s, K};
use crate::{store, web, win};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{BytesReceivedChangedEventHandler, StateChangedEventHandler};

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Item { pub id: u32, pub path: String, pub url: String, pub got: i64, pub total: i64, pub state: String, pub when: u64,
    #[serde(skip)] pub speed: i64, #[serde(skip)] pub tab: u32, #[serde(skip)] op: Option<ICoreWebView2DownloadOperation>, #[serde(skip)] at: Option<(Instant, i64)>, #[serde(skip)] private: bool }

pub struct Downloads { pub list: Vec<Item>, next: u32 }

impl Downloads {
    pub fn load() -> Downloads {
        let mut list: Vec<Item> = store::read("downloads.json").and_then(|x| serde_json::from_slice(&x).ok()).unwrap_or_default();
        for x in &mut list { if x.state == "running" || x.state == "paused" { x.state = "failed".into() } }
        let next = list.iter().map(|x| x.id).max().unwrap_or(0) + 1;
        Downloads { list, next }
    }
    pub fn save(&mut self) {
        let most = i(K::DL_KEEP) as usize;
        let mut spare = self.list.iter().filter(|x| x.op.is_none()).count().saturating_sub(most);
        self.list.retain(|x| if spare > 0 && x.op.is_none() { spare -= 1; false } else { true });
        let keep: Vec<&Item> = self.list.iter().filter(|x| !x.private).collect();
        if let Ok(v) = serde_json::to_vec(&keep) { store::write("downloads.json", v) }
    }
    pub fn running(&self) -> usize { self.list.iter().filter(|x| x.state == "running").count() }
    pub fn busy(&self, tab: u32) -> bool { self.list.iter().any(|x| x.tab == tab && x.op.is_some()) }
    pub fn clear(&mut self) { self.list.retain(|x| x.op.is_some()); self.save(); }
    pub fn rows(&self) -> serde_json::Value {
        self.list.iter().rev().map(|x| serde_json::json!({
            "id": x.id, "name": Path::new(&x.path).file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), "path": x.path, "url": x.url,
            "got": x.got, "total": x.total, "state": x.state, "speed": x.speed, "when": x.when, "exists": x.state != "done" || Path::new(&x.path).exists() })).collect()
    }
}

/// `file.pdf`, `file (1).pdf`… in the folder, whichever is free.
pub fn free_name(folder: &Path, name: &str) -> PathBuf {
    let name = win::file_name(name);
    let (stem, ext) = match name.rsplit_once('.') { Some((a, b)) if !a.is_empty() => (a.to_string(), format!(".{b}")), _ => (name.clone(), String::new()) };
    (0..10_000).map(|n| folder.join(if n == 0 { name.clone() } else { format!("{stem} ({n}){ext}") })).find(|p| !p.exists()).unwrap_or_else(|| folder.join(name))
}

/// Asks where a file goes, then lets it begin. Runs with the app free.
pub fn ask(tab: u32, a: ICoreWebView2DownloadStartingEventArgs, d: ICoreWebView2Deferral, op: ICoreWebView2DownloadOperation) {
    let h = app::with(|x| x.front()).flatten().unwrap_or(0);
    let name = web::text(|p| unsafe { a.ResultFilePath(p) });
    let name = Path::new(&name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    unsafe {
        match win::save_as(h, &name) {
            Some(p) => { let _ = a.SetResultFilePath(&web::h(&p)); let _ = d.Complete(); post(move |x| x.download_started(tab, op)) }
            None => { let _ = a.SetCancel(true); let _ = d.Complete(); }
        }
    }
}
/// Puts the file in the folder the settings name.
pub fn aim(a: &ICoreWebView2DownloadStartingEventArgs) {
    let folder = s(K::DL_FOLDER);
    if folder.is_empty() || !Path::new(&*folder).is_dir() { return; }
    let name = web::text(|p| unsafe { a.ResultFilePath(p) });
    let Some(name) = Path::new(&name).file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
    unsafe { let _ = a.SetResultFilePath(&web::h(&free_name(Path::new(&*folder), &name).to_string_lossy())); }
}

impl App {
    pub fn download_started(&mut self, tab: u32, op: ICoreWebView2DownloadOperation) {
        let id = self.downloads.next;
        self.downloads.next += 1;
        let mut token = 0;
        unsafe {
            let _ = op.add_BytesReceivedChanged(&BytesReceivedChangedEventHandler::create(Box::new(move |_, _| { post(move |a| a.download_moved(id, false)); Ok(()) })), &mut token);
            let _ = op.add_StateChanged(&StateChangedEventHandler::create(Box::new(move |_, _| { post(move |a| a.download_moved(id, true)); Ok(()) })), &mut token);
        }
        self.downloads.list.push(Item { id, path: web::text(|p| unsafe { op.ResultFilePath(p) }), url: web::text(|p| unsafe { op.Uri(p) }), state: "running".into(), when: app::now(), tab,
            private: self.tabs.get(&tab).is_none_or(|t| t.private), op: Some(op), ..Default::default() });
        self.download_moved(id, true);
        if b(K::DL_PAGE) { self.internal("downloads") }
        // A tab opened only to hand over a file has nothing to show.
        if self.tabs.get(&tab).is_some_and(|t| t.title.is_empty() && t.opener.is_some() && t.view.as_ref().is_some_and(|v| v.url() == "about:blank")) { self.close_tab(tab) }
    }
    fn download_moved(&mut self, id: u32, news: bool) {
        let Some(x) = self.downloads.list.iter_mut().find(|x| x.id == id) else { return };
        let Some(op) = x.op.clone() else { return };
        let at = Instant::now();
        if !news && x.at.is_some_and(|(t, _)| at.duration_since(t).as_millis() < 300) { return; }
        let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
        let mut why = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
        unsafe {
            let _ = op.BytesReceived(&mut x.got);
            let _ = op.TotalBytesToReceive(&mut x.total);
            let _ = op.State(&mut state);
            let _ = op.InterruptReason(&mut why);
        }
        if let Some((t, was)) = x.at { let ms = at.duration_since(t).as_millis() as i64; if ms > 0 { x.speed = (x.got - was).max(0) * 1000 / ms } }
        x.at = Some((at, x.got));
        let can_resume = web::flag(|p| unsafe { op.CanResume(p) });
        x.state = match state {
            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => "done",
            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => match why {
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => "paused",
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => "cancelled",
                _ if can_resume => "paused",
                _ => "failed",
            },
            _ => "running",
        }.into();
        if x.state != "running" { x.speed = 0 }
        if matches!(x.state.as_str(), "done" | "failed" | "cancelled") { x.op = None; x.tab = 0; self.downloads.save() }
        if news { for w in &self.wins { win::invalidate(w.id) } }
        self.push_downloads();
    }
    pub fn push_downloads(&self) {
        let open = self.tabs.values().filter(|t| web::own(&t.url).is_some_and(|n| n.starts_with("downloads"))).filter_map(|t| t.view.as_ref()).filter(|v| v.shown);
        for v in open { v.send(&serde_json::json!({"push": "downloads", "rows": self.downloads.rows()}).to_string()) }
    }
    pub fn download_do(&mut self, id: u32, what: &str) -> Result<(), String> {
        let x = self.downloads.list.iter_mut().find(|x| x.id == id).ok_or("It isn't in the list any more")?;
        let (op, path, url) = (x.op.clone(), x.path.clone(), x.url.clone());
        unsafe {
            match (what, op) {
                ("pause", Some(op)) => op.Pause().map_err(|e| e.message())?,
                ("resume", Some(op)) => op.Resume().map_err(|e| e.message())?,
                ("cancel", Some(op)) => op.Cancel().map_err(|e| e.message())?,
                ("open", _) if Path::new(&path).exists() => win::open_outside(&path),
                ("show", _) if Path::new(&path).exists() => win::show_in_folder(&path),
                ("open" | "show", _) => return Err("The file isn't there any more".into()),
                ("retry", None) => { self.downloads.list.retain(|x| x.id != id); self.open_in_front(&url); }
                ("remove", None) => { self.downloads.list.retain(|x| x.id != id); self.downloads.save() }
                _ => return Err("That can't be done now".into()),
            }
        }
        if what == "pause" || what == "resume" || what == "cancel" { self.download_moved(id, true) } else { self.push_downloads() }
        Ok(())
    }
}
