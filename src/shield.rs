//! The ad blocker: a small extension without a line of code of its own running
//! in the background. Chromium's network stack does the blocking, so it costs
//! this process nothing. `Blocker` stands in where extensions can't run.

use crate::settings::{self, K};
use crate::filters::{self, Compiled, Hide, ALLOW, BLOCK, CLEAN, IMPORTANT};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const BUILTIN: &str = include_str!("../assets/shield/domains.txt");
const SLOTS: &str = include_str!("../assets/shield/slots.css");
const YOUTUBE_CSS: &str = include_str!("../assets/shield/youtube.css");
const YOUTUBE_JS: &str = include_str!("../assets/shield/youtube.js");
const PAGE_JS: &str = include_str!("../assets/shield/page.js");
const PART_JS: &str = include_str!("../assets/shield/part.js");
const HIDE_JS: &str = include_str!("../assets/shield/hide.js");
const GPC_JS: &str = include_str!("../assets/shield/gpc.js");
const YOUTUBE: &[&str] = &["youtube.com", "youtube-nocookie.com"];

/// Slots with names too plain to hide everywhere.
const SITE_SLOTS: &[(&[&str], &str)] = &[
    (&["as.com", "elpais.com"], ".ad"),
    (&["theguardian.com"], ".top-fronts-banner-ad-container"),
    (&["independent.co.uk", "the-independent.com"], "#billboard-wrapper"),
    (&["cnn.com"], ".ad-slot-header__wrapper"),
    (&["albumoftheyear.org"], ".headerAd, .homePageAdSquare"),
    (&["reddit.com"], "shreddit-ad-post, shreddit-comments-page-ad, shreddit-sidebar-ad, shreddit-dynamic-ad-link, comment-tree-ad, .promotedlink"),
    (&["soundcloud.com"], ".bannerAd"),
];
/// Blocked on SoundCloud only: podcast players elsewhere need them.
const SOUNDCLOUD: &[&str] = &["adswizz.com", "htlbid.com"];

/// Names that track and do nothing else. DNR has no wildcards here, so every utm_ in use is listed.
const TRACKING: &[&str] = &[
    "fbclid", "gclid", "gclsrc", "dclid", "gbraid", "wbraid", "msclkid", "yclid", "ysclid", "twclid", "ttclid", "li_fat_id", "epik",
    "mc_cid", "mc_eid", "igshid", "igsh", "_hsenc", "_hsmi", "__hstc", "__hssc", "__hsfp", "hsCtaTracking", "mkt_tok", "oly_anon_id", "oly_enc_id",
    "vero_id", "vero_conv", "_openstat", "wickedid", "srsltid",
    "utm_source", "utm_medium", "utm_campaign", "utm_term", "utm_content", "utm_id", "utm_source_platform", "utm_creative",
    "utm_creative_format", "utm_marketing_tactic", "utm_name", "utm_cid", "utm_reader", "utm_referrer", "utm_social", "utm_social-type",
    "utm_social_type", "utm_brand", "utm_place", "utm_pubreferrer", "utm_swu", "utm_viz_id", "utm_keyword", "utm_keywords", "utm_campaignid",
    "utm_campaign_id", "utm_campaign_name", "utm_adgroup", "utm_adgroupid", "utm_adset", "utm_ad", "utm_adid", "utm_matchtype", "utm_network",
    "utm_device", "utm_placement", "utm_position", "utm_audience", "utm_channel", "utm_email", "utm_newsletter", "utm_affiliate", "utm_partner",
    "utm_product", "utm_type", "utm_date", "utm_int", "utm_klaviyo_id", "utm_user", "utm_userid", "utm_track", "utm_tracking", "utm_uid",
    "utm_medium_type", "utm_geo", "utm_target", "utm_targetid", "utm_extension", "utm_region", "utm_format", "utm_banner", "utm_subsource", "utm_hash", "utm_section",
];

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct Config {
    pub on: bool,
    pub slots: bool,
    pub youtube: bool,
    pub gpc: bool,
    pub click_ids: bool,
    pub paused: Vec<String>,
    pub extra: Vec<String>,
    pub listed: Vec<String>,
    /// Rusearch's own blocker is the one chosen.
    pub own: bool,
    /// Without expressions, after Chromium turned some down.
    pub plain: bool,
    /// Everything the lists say, where Rusearch's own blocker does the work.
    #[serde(skip)]
    pub full: Option<Arc<Compiled>>,
}

impl Config {
    /// Call on the UI thread, where the settings live. `listed` comes from `refresh`.
    pub fn from_settings(listed: Vec<String>) -> Config {
        Config {
            on: settings::b(K::SHIELD), slots: settings::b(K::SHIELD_SLOTS), youtube: settings::b(K::SHIELD_YT),
            gpc: settings::b(K::GPC), click_ids: settings::b(K::CLICK_IDS),
            paused: settings::l(K::SHIELD_OFF).to_vec(), extra: settings::l(K::SHIELD_EXTRA).to_vec(), listed, full: None, plain: false, own: settings::is(K::BLOCKER, "builtin"),
        }
    }
    fn paused(&self) -> Vec<String> { covered(self.paused.iter().filter_map(|s| typed_site(s)).collect()) }
    fn extra(&self) -> Vec<String> { covered(self.extra.iter().filter_map(|s| typed_site(s)).collect()) }
}

pub fn needed(c: &Config) -> bool { c.on || c.gpc || c.click_ids }

// ── Names ────────────────────────────────────────────────────────────────

/// Lowercase ASCII, or None if it isn't a host name. One bad name in a rule
/// or a match pattern makes Chromium refuse the whole extension.
pub fn domain(s: &str) -> Option<String> {
    let s = s.trim().trim_end_matches('.');
    if s.is_empty() || s.len() > 253 { return None; }
    let out = if s.is_ascii() { s.to_ascii_lowercase() } else {
        s.to_lowercase().split('.').map(|l| if l.is_ascii() { Some(l.to_string()) } else { punycode(l) }).collect::<Option<Vec<_>>>()?.join(".")
    };
    let fine = |l: &str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    (out.len() <= 253 && out.split('.').all(fine)).then_some(out)
}

/// RFC 3492 for one label.
fn punycode(label: &str) -> Option<String> {
    let chars: Vec<u32> = label.chars().map(|c| c as u32).collect();
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    if basic > 0 { out.push('-'); }
    let (mut n, mut delta, mut bias, mut done) = (128u32, 0u32, 72u32, basic);
    while (done as usize) < chars.len() {
        let next = chars.iter().copied().filter(|&c| c >= n).min()?;
        delta = delta.checked_add((next - n).checked_mul(done + 1)?)?;
        n = next;
        for &c in &chars {
            if c < n { delta = delta.checked_add(1)?; }
            if c != n { continue; }
            let (mut q, mut k) = (delta, 36);
            loop {
                let t = k.max(bias + 1).min(bias + 26) - bias;
                let digit = if q < t { q } else { t + (q - t) % (36 - t) };
                out.push((if digit < 26 { b'a' + digit as u8 } else { b'0' + (digit - 26) as u8 }) as char);
                if q < t { break; }
                q = (q - t) / (36 - t);
                k += 36;
            }
            done += 1;
            delta = if done == basic + 1 { delta / 700 } else { delta / 2 };
            delta += delta / done;
            let mut k = 0;
            while delta > 455 { delta /= 35; k += 36; }
            bias = k + 36 * delta / (delta + 38);
            delta = 0;
        }
        delta += 1;
        n += 1;
    }
    Some(format!("xn--{out}"))
}

/// What a person typed for a site: maybe a whole address, or with www.
fn typed_site(s: &str) -> Option<String> {
    let s = s.trim();
    let s = s.split_once("://").map_or(s, |(_, r)| r);
    let s = s.split(['/', '?', '#']).next()?;
    let s = s.rsplit('@').next()?;
    let s = s.split(':').next()?.trim_start_matches("*.").trim_start_matches('.');
    let d = domain(s)?;
    let bare = d.strip_prefix("www.").filter(|r| r.contains('.')).map(str::to_string);
    Some(bare.unwrap_or(d))
}

pub fn is_ip(host: &str) -> bool { host.rsplit('.').next().is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit())) }

fn under(host: &str, site: &str) -> bool {
    host.strip_suffix(site).is_some_and(|r| r.is_empty() || r.ends_with('.'))
}

/// Sorted, without doubles and without names already covered by a parent.
pub fn covered(mut all: Vec<String>) -> Vec<String> {
    // Compared from the last label, a parent comes right before all its children.
    all.sort_unstable_by(|a, b| a.rsplit('.').cmp(b.rsplit('.')));
    let mut kept = 0;
    for i in 0..all.len() {
        if kept > 0 && under(&all[i], &all[kept - 1]) { continue; }
        all.swap(kept, i);
        kept += 1;
    }
    all.truncate(kept);
    all.shrink_to_fit();
    all
}

// ── Filter lists ─────────────────────────────────────────────────────────

/// The name itself, then each one above it.
pub fn parents(host: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(host), |h| h.split_once('.').map(|(_, r)| r))
}

const LIST_BYTES: usize = 48 << 20;

/// The lists uBlock Origin starts with, and where each is inside its download, for the first start.
const STANDARD: &[(&str, &str)] = &[
    ("https://ublockorigin.github.io/uAssets/filters/filters.min.txt", "ublock/filters.min.txt"),
    ("https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt", "ublock/unbreak.min.txt"),
    ("https://ublockorigin.github.io/uAssets/filters/quick-fixes.min.txt", "ublock/quick-fixes.min.txt"),
    ("https://ublockorigin.github.io/uAssets/filters/privacy.min.txt", "ublock/privacy.min.txt"),
    ("https://ublockorigin.github.io/uAssets/filters/badware.min.txt", "ublock/badware.min.txt"),
    ("https://ublockorigin.github.io/uAssets/thirdparties/easylist.txt", "thirdparties/easylist/easylist.txt"),
    ("https://ublockorigin.github.io/uAssets/thirdparties/easyprivacy.txt", "thirdparties/easylist/easyprivacy.txt"),
    ("https://malware-filter.gitlab.io/urlhaus-filter/urlhaus-filter-agh-online.txt", "thirdparties/urlhaus-filter/urlhaus-filter-online.txt"),
    ("https://pgl.yoyo.org/adservers/serverlist.php?hostformat=hosts&showintro=1&mimetype=plaintext", "thirdparties/pgl.yoyo.org/as/serverlist"),
];
fn trusted(url: &str) -> bool { url.starts_with("https://ublockorigin.github.io/uAssets/filters/") }

fn list_dir() -> std::path::PathBuf { crate::store::dir().join("lists") }
fn list_name(url: &str) -> String { format!("{}.txt", &hex(&Sha256::digest(url))[..24]) }
fn wanted(mine: &[String], standard: bool) -> Vec<String> {
    let mut all: Vec<String> = if standard { STANDARD.iter().map(|(u, _)| u.to_string()).collect() } else { vec![] };
    for u in mine.iter().map(|u| u.trim()).filter(|u| !u.is_empty()) { if !all.iter().any(|a| a == u) { all.push(u.into()) } }
    all
}

/// Changes when the lists on disk do, or what is made of them.
pub fn stamp(mine: &[String], standard: bool, c: &Config) -> String {
    let mut h = Sha256::new();
    h.update(concat!(env!("CARGO_PKG_VERSION"), "/", include_str!("filters.rs")));
    h.update([c.on, c.slots, c.youtube, c.gpc, c.click_ids, c.own, c.plain].map(u8::from));
    for l in [&c.paused, &c.extra] { h.update(json!(l).to_string()); }
    for js in [PAGE_JS, PART_JS, HIDE_JS, YOUTUBE_JS, include_str!("shield.rs")] { h.update(js) }
    for u in wanted(mine, standard) {
        h.update(&u);
        if let Ok(m) = fs::metadata(list_dir().join(list_name(&u))) {
            h.update(m.len().to_le_bytes());
            if let Some(d) = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) { h.update(d.as_millis().to_le_bytes()); }
        }
    }
    hex(&h.finalize())
}

/// Fetches the lists that are older than `days` or missing. True if any came in. Not for the UI thread.
pub fn refresh(mine: &[String], standard: bool, days: u32) -> bool {
    fetch_lists(&list_dir(), &wanted(mine, standard), Duration::from_secs(days as u64 * 86400), |u| crate::net::get(u, LIST_BYTES, 60_000))
}
fn fetch_lists(dir: &Path, urls: &[String], keep: Duration, get: impl Fn(&str) -> Result<Vec<u8>, String>) -> bool {
    let _ = fs::create_dir_all(dir);
    let names: HashSet<String> = urls.iter().map(|u| list_name(u)).collect();
    let mut some = false;
    for url in urls {
        let path = dir.join(list_name(url));
        // A date in the future counts as old.
        if fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < keep) { continue; }
        let Some(b) = get(url).ok().filter(|b| looks_like_list(b)) else { continue };
        let part = path.with_extension("part");
        if fs::write(&part, &b).and_then(|_| fs::rename(&part, &path)).is_err() { let _ = fs::remove_file(&part); continue; }
        some = true;
    }
    for f in fs::read_dir(dir).into_iter().flatten().flatten() {
        if !f.file_name().to_str().is_some_and(|n| names.contains(n)) { let _ = fs::remove_file(f.path()); }
    }
    some
}

/// The first start has no lists yet: those in uBlock Origin's download do until newer ones are in.
/// They are given an old date, so that they are asked for at once.
pub fn seed(zip: &Path) {
    let dir = list_dir();
    if STANDARD.iter().all(|(u, _)| dir.join(list_name(u)).exists()) { return; }
    let Some(mut z) = fs::File::open(zip).ok().and_then(|f| zip::ZipArchive::new(f).ok()) else { return };
    let _ = fs::create_dir_all(&dir);
    for (url, inside) in STANDARD {
        let path = dir.join(list_name(url));
        if path.exists() { continue; }
        let name = z.file_names().find(|n| n.ends_with(&format!("/assets/{inside}"))).map(str::to_string);
        let Some(mut from) = name.and_then(|n| z.by_name(&n).ok()) else { continue };
        let part = path.with_extension("part");
        let done = fs::File::create(&part).and_then(|mut to| { io::copy(&mut from, &mut to)?; to.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000)) });
        if done.and_then(|_| fs::rename(&part, &path)).is_err() { let _ = fs::remove_file(&part); }
    }
}

/// Reading the lists takes a hundred megabytes for a moment, which a program that goes on
/// running wouldn't give back. So another of ours does it and leaves.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Job { pub mine: Vec<String>, pub standard: bool, pub soft: Config, pub ext: Config, pub stamp: String }

impl Job {
    /// True if the extension is another one now.
    pub fn send(&self) -> io::Result<bool> {
        use std::io::Write;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const BELOW_NORMAL: u32 = 0x4000;
        let mut p = Command::new(std::env::current_exe()?).arg("--read-lists").arg(crate::store::dir()).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(BELOW_NORMAL).spawn()?;
        if let Some(mut i) = p.stdin.take() { i.write_all(&serde_json::to_vec(self)?)?; }
        match p.wait()?.code() { Some(10) => Ok(false), Some(11) => Ok(true), _ => Err(io::Error::other("the lists couldn't be read")) }
    }
    pub fn run(self) -> io::Result<bool> {
        let mut made = compile(&self.mine, self.standard);
        let soft = Config { listed: std::mem::take(&mut made.sites), ..self.soft };
        let blocker = if soft.own { Blocker::with(&soft, std::mem::take(&mut made.hide)) } else { Blocker::new(&soft) };
        let ext = if !self.ext.on { self.ext } else if self.ext.own { Config { full: Some(Arc::new(made)), ..self.ext } } else { Config { listed: soft.listed, ..self.ext } };
        let changed = write(&crate::store::dir().join("shield"), &ext)?;
        blocker.save(&kept(), &self.stamp)?;
        Ok(changed)
    }
}
/// The other program's side: 10 or 11 for whether anything changed.
pub fn read_lists(data: &Path) -> i32 {
    crate::store::init(data.to_path_buf());
    let job = io::read_to_string(io::stdin()).ok().and_then(|t| serde_json::from_str::<Job>(&t).ok());
    match job.map(Job::run) { Some(Ok(changed)) => 10 + changed as i32, _ => 1 }
}
pub fn kept() -> std::path::PathBuf { crate::store::dir().join("shield.bin") }

pub fn any_lists(mine: &[String], standard: bool) -> bool { wanted(mine, standard).iter().any(|u| list_dir().join(list_name(u)).exists()) }
/// The extension is there and whole, as `write` left it.
pub fn written(dir: &Path) -> bool { dir.join("hash").exists() }

/// Reads what is on disk. Takes a second or so.
pub fn compile(mine: &[String], standard: bool) -> Compiled {
    let mut l = filters::Lists::default();
    for u in wanted(mine, standard) {
        if let Ok(b) = fs::read(list_dir().join(list_name(&u))) { l.add(&String::from_utf8_lossy(&b), trusted(&u)); }
    }
    l.finish()
}

/// Not the sign-in page of a hotel's network.
fn looks_like_list(b: &[u8]) -> bool {
    let start = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b).trim_ascii_start();
    !start.is_empty() && start[0] != b'<' && start[0] != b'{' && !b[..b.len().min(4096)].contains(&0)
}

fn hex(b: &[u8]) -> String { b.iter().map(|b| format!("{b:02x}")).collect() }

// ── The extension ────────────────────────────────────────────────────────

// Over what filters.rs gives its rules, where one must win from those.
const PAUSED: u32 = 20;
const HEADERS: u32 = 30;
const SIGNED: u32 = CLEAN + 2;

fn rules(c: &Config, paused: &[String]) -> Vec<Value> {
    const EVERY: &[&str] = &["main_frame", "sub_frame", "stylesheet", "script", "image", "font", "object", "xmlhttprequest", "ping", "csp_report", "media", "websocket", "other"];
    let mut out: Vec<Value> = vec![];
    // Chromium refuses empty domain lists, so they are left out.
    let mut add = |priority: u32, action: Value, mut condition: Value, not_from: &[String]| {
        if !not_from.is_empty() { condition["excludedInitiatorDomains"] = json!(not_from); }
        out.push(json!({ "id": out.len() + 1, "priority": priority, "action": action, "condition": condition }));
    };
    let block = || json!({"type": "block"});
    if c.on {
        let extra = c.extra();
        let mut all: Vec<String> = BUILTIN.lines().map(str::to_string).collect();
        all.extend_from_slice(&extra);
        all.extend(c.listed.iter().filter_map(|d| domain(d)));
        add(BLOCK, block(), json!({"requestDomains": covered(all), "domainType": "thirdParty"}), paused);
        if !extra.is_empty() {
            // What was named by hand goes over what a list allows.
            if c.full.is_some() { add(IMPORTANT + 1, block(), json!({"requestDomains": extra, "domainType": "thirdParty"}), paused); }
            // ads.example.com, named by hand, goes on example.com too, but never breaks a visit to itself.
            let not: Vec<String> = covered(paused.iter().chain(&extra).cloned().collect());
            add(BLOCK, block(), json!({"requestDomains": extra, "domainType": "firstParty"}), &not);
        }
        add(BLOCK, block(), json!({"requestDomains": SOUNDCLOUD, "initiatorDomains": ["soundcloud.com"]}), paused);
        add(BLOCK, block(), json!({"urlFilter": "||api-v2.soundcloud.com/audio-ads"}), paused);
        if c.youtube {
            for path in ["/api/stats/ads", "/pagead/", "/ptracking", "/get_midroll_info", "/youtubei/v1/player/ad_break", "/pcs/activeview", "/api/stats/qoe?*adformat="] {
                add(BLOCK, block(), json!({"urlFilter": format!("||youtube.com{path}")}), paused);
            }
            add(BLOCK, block(), json!({"urlFilter": "||google.com/pagead/", "initiatorDomains": YOUTUBE}), paused);
            add(BLOCK, block(), json!({"urlFilter": "||imasdk.googleapis.com/", "initiatorDomains": YOUTUBE}), paused);
            // YouTube's test for a blocker: one line that sets a flag.
            add(ALLOW, json!({"type": "allow"}), json!({"urlFilter": "||static.doubleclick.net/instream/ad_status.js", "initiatorDomains": YOUTUBE}), &[]);
        }
        if !paused.is_empty() {
            // Also frees what the site's own frames ask for.
            add(PAUSED, json!({"type": "allowAllRequests"}), json!({"requestDomains": paused, "resourceTypes": ["main_frame"]}), &[]);
        }
    }
    if c.click_ids {
        let strip = |more: &[&str]| json!({"type": "redirect", "redirect": {"transform": {"queryTransform": {"removeParams": ([TRACKING, more].concat())}}}});
        let page = || json!({"resourceTypes": ["main_frame"], "requestMethods": ["get"]});
        let mut anywhere = page();
        if !paused.is_empty() { anywhere["excludedRequestDomains"] = json!(paused); }
        let mut shared = anywhere.clone();
        shared["requestDomains"] = json!(["youtube.com", "youtu.be", "spotify.com"]);
        add(CLEAN - 2, strip(&[]), anywhere, &[]);
        add(CLEAN - 1, strip(&["si"]), shared, &[]);
        // A signed address breaks when anything is taken out of it.
        let mut signed = page();
        signed["regexFilter"] = json!("[?&](x-amz-signature|x-goog-signature|signature|sig)=");
        add(SIGNED, json!({"type": "allow"}), signed, &[]);
    }
    if c.gpc {
        add(HEADERS, json!({"type": "modifyHeaders", "requestHeaders": [{"header": "Sec-GPC", "operation": "set", "value": "1"}]}), json!({"resourceTypes": EVERY}), &[]);
    }
    if let Some(f) = c.full.as_ref().filter(|_| c.on) {
        for r in &f.rules {
            let mut r = r.clone();
            // The one that changes an address is the only one that does.
            if c.click_ids { if let Some(p) = r.pointer_mut("/action/redirect/transform/queryTransform/removeParams").and_then(|p| p.as_array_mut()) { p.extend(TRACKING.iter().filter(|t| **t != "sig").map(|t| json!(t))) } }
            r["id"] = json!(out.len() + 1);
            if !paused.is_empty() {
                let not = r["condition"].as_object_mut().map(|c| c.entry("excludedInitiatorDomains").or_insert(json!([])));
                if let Some(Value::Array(a)) = not { a.extend(paused.iter().filter(|p| !a.contains(&json!(p))).map(|p| json!(p)).collect::<Vec<_>>()) }
            }
            out.push(r);
        }
        if c.plain { out.retain(|r| r["condition"].get("regexFilter").is_none()) }
    }
    out
}


fn patterns<S: AsRef<str>>(sites: &[S]) -> Vec<String> {
    sites.iter().map(|s| s.as_ref()).map(|s| if is_ip(s) { format!("*://{s}/*") } else { format!("*://*.{s}/*") }).collect()
}

fn youtube_js(paused: &[String]) -> String {
    YOUTUBE_JS.replacen("var PAUSED = [];", &format!("var PAUSED = {};", json!(paused)), 1)
}

const EVERYWHERE: &[&str] = &["http://*/*", "https://*/*"];
fn hide_js(how: &str, paused: &[String]) -> String { tight(&HIDE_JS.replacen("})(HOW, SKIP);", &format!("}})({}, {});", json!(how), json!(paused)), 1)) }
/// Without what only we read: every page that runs it parses it.
fn tight(js: &str) -> String { js.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("//")).collect::<Vec<_>>().join("\n") }

fn hide(selector: &str) -> String { format!("{selector} {{ display: none !important; }}\n") }

/// Every file of the extension, the manifest without its version.
fn files(c: &Config) -> (Value, Vec<(String, String)>) {
    let paused = c.paused();
    let mut files: Vec<(String, String)> = vec![];
    let mut scripts = vec![];
    if c.gpc {
        files.push(("gpc.js".into(), GPC_JS.into()));
        scripts.push(json!({"matches": ["<all_urls>"], "js": ["gpc.js"], "world": "MAIN", "run_at": "document_start", "all_frames": true, "match_origin_as_fallback": true}));
    }
    let not = patterns(&paused);
    let mut script = |mut v: Value| {
        v["run_at"] = json!("document_start");
        if !not.is_empty() { v["exclude_matches"] = json!(not); }
        scripts.push(v);
    };
    let full = c.full.as_ref().filter(|_| c.on);
    if let Some(f) = full {
        if c.slots {
            files.push(("hide.js".into(), hide_js("site", &paused)));
            script(json!({"matches": EVERYWHERE, "js": ["hide.js"], "world": "MAIN"}));
        }
        let engine = PAGE_JS.trim_end().trim_end_matches(';').replacen("})(PAGE)", "})({ scripts: on, steps: [] })", 1);
        // YouTube has a script of its own, and two that change the same thing trip over each other.
        let mut skip = paused.clone();
        if c.youtube { skip.extend(YOUTUBE.iter().map(|s| s.to_string())) }
        let part = tight(&PART_JS.replacen("SKIP", &json!(skip).to_string(), 1).replacen("ENGINE", &engine, 1));
        for (i, p) in f.parts.iter().enumerate() {
            let name = format!("p{i}.js");
            // The two that would end the text, or be lost in it.
            let data = p.data.replace('\\', "\\\\").replace('\'', "\\'");
            files.push((name.clone(), format!("{part}('[{data}]');")));
            script(json!({"matches": EVERYWHERE, "include_globs": p.globs, "js": [name], "world": "MAIN", "all_frames": true, "match_origin_as_fallback": true}));
        }
        for (name, text, _) in filters::STAND_INS { files.push((name.to_string(), text.to_string())); }
    }
    if c.on && c.slots && full.is_none() {
        files.push(("slots.css".into(), SLOTS.into()));
        script(json!({"matches": ["http://*/*", "https://*/*"], "css": ["slots.css"]}));
        for (sites, selector) in SITE_SLOTS {
            let name = format!("{}.css", sites[0]);
            files.push((name.clone(), hide(selector)));
            script(json!({"matches": patterns(sites), "css": [name]}));
        }
    }
    if c.on && c.youtube {
        files.push(("youtube.css".into(), YOUTUBE_CSS.into()));
        files.push(("youtube.js".into(), youtube_js(&paused)));
        script(json!({"matches": patterns(YOUTUBE), "css": ["youtube.css"]}));
        script(json!({"matches": patterns(YOUTUBE), "js": ["youtube.js"], "world": "MAIN", "all_frames": true}));
    }
    files.push(("rules.json".into(), Value::Array(rules(c, &paused)).to_string()));
    let mut manifest = json!({
        "manifest_version": 3,
        "name": "Rusearch Shield",
        "description": "Rusearch's own ad blocker. Its choices are in Settings, under Privacy.",
        // The first with match_origin_as_fallback.
        "minimum_chrome_version": "119",
        "permissions": ["declarativeNetRequest"],
        "host_permissions": ["<all_urls>"],
        "declarative_net_request": {"rule_resources": [{"id": "rules", "enabled": true, "path": "rules.json"}]},
    });
    if !scripts.is_empty() { manifest["content_scripts"] = json!(scripts); }
    if full.is_some() { manifest["web_accessible_resources"] = json!([{"resources": filters::STAND_INS.iter().map(|s| s.0).collect::<Vec<_>>(), "matches": ["<all_urls>"], "use_dynamic_url": true}]); }
    (manifest, files)
}

/// Writes the extension into `dir`, its own folder. True if anything changed:
/// Chromium must then be given the folder again.
pub fn write(dir: &Path, c: &Config) -> io::Result<bool> {
    let (mut manifest, mut files) = files(c);
    let mut hash = Sha256::new();
    hash.update(manifest.to_string());
    for (name, text) in &files {
        for part in [name, text] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
    }
    let hash = hash.finalize();
    // A version of its own for every content, so Chromium can't mistake one for another.
    let n = |i: usize| u16::from_be_bytes([hash[i], hash[i + 1]]);
    manifest["version"] = json!(format!("1.{}.{}.{}", n(0), n(2), n(4)));
    files.push(("manifest.json".into(), manifest.to_string()));
    let hash = hex(&hash);
    let mark = dir.join("hash");
    if fs::read_to_string(&mark).is_ok_and(|h| h == hash) && files.iter().all(|(n, t)| fs::metadata(dir.join(n)).is_ok_and(|m| m.len() == t.len() as u64)) {
        return Ok(false);
    }
    fs::create_dir_all(dir)?;
    // The mark goes first and comes back last: a write cut short is done again.
    match fs::remove_file(&mark) { Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e), _ => {} }
    for f in fs::read_dir(dir)?.flatten() {
        let name = f.file_name();
        let stale = !files.iter().any(|(n, _)| name == **n);
        // `_metadata` is Chromium's compiled form of the rules, which it replaces itself.
        if stale && f.file_type().is_ok_and(|t| t.is_file()) { let _ = fs::remove_file(f.path()); }
    }
    for (name, text) in &files {
        // Chromium may hold one for a moment as it reads.
        let mut tries = 0;
        while let Err(e) = fs::write(dir.join(name), text) {
            tries += 1;
            if tries > 20 { return Err(e); }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fs::write(&mark, hash)?;
    Ok(true)
}

// ── Without extensions ───────────────────────────────────────────────────

/// Answers for one request at a time, from eight bytes a site.
#[derive(Default)]
pub struct Blocker { all: Vec<u64>, extra: Vec<String>, paused: Vec<String>, slots: bool, youtube: bool, pages: Hide }

/// The sites blocked with no list at all.
pub fn best_known() -> Vec<String> { BUILTIN.lines().map(String::from).collect() }

/// FNV-1a from the end, so one pass gives the hash of a host and all its parents.
fn suffix_hashes(host: &str, mut found: impl FnMut(u64) -> bool) -> bool {
    let mut h = 0xcbf29ce484222325u64;
    for &b in host.as_bytes().iter().rev() {
        if b == b'.' && found(h) { return true; }
        h = (h ^ b.to_ascii_lowercase() as u64).wrapping_mul(0x100000001b3);
    }
    !host.is_empty() && found(h)
}
pub fn whole_hash(host: &str) -> u64 {
    let mut last = 0;
    suffix_hashes(host, |h| { last = h; false });
    last
}

/// The part of a host someone can register, near enough: Chromium's list of
/// suffixes isn't ours to ask, and a wrong guess only lets a request through.
pub fn registrable(host: &str) -> &str {
    let mut dots = host.rmatch_indices('.').map(|(i, _)| i);
    let (Some(tld), Some(second)) = (dots.next(), dots.next()) else { return host };
    let middle = &host[second + 1..tld];
    let shared = host.len() - tld == 3 && matches!(middle, "co" | "com" | "org" | "net" | "gov" | "gob" | "ac" | "edu" | "or" | "ne" | "go" | "gv" | "ltd" | "plc" | "me" | "nom" | "in" | "id");
    if !shared { return &host[second + 1..]; }
    dots.next().map_or(host, |i| &host[i + 1..])
}

impl Blocker {
    pub fn new(c: &Config) -> Blocker {
        if !c.on { return Blocker::default(); }
        let extra = c.extra();
        let mut all: Vec<u64> = BUILTIN.lines().chain(extra.iter().map(|s| &**s)).chain(c.listed.iter().map(|s| &**s)).map(whole_hash).collect();
        all.sort_unstable();
        all.dedup();
        all.shrink_to_fit();
        Blocker { all, extra, paused: c.paused(), slots: c.slots, youtube: c.youtube, pages: Hide::default() }
    }
    pub fn with(c: &Config, pages: Hide) -> Blocker { Blocker { pages, ..Blocker::new(c) } }
    /// Keeps what the lists came to, so that the next start needn't read them.
    pub fn save(&self, path: &Path, stamp: &str) -> io::Result<()> {
        let mut out = stamp.as_bytes().to_vec();
        out.extend((self.all.len() as u32).to_le_bytes());
        self.all.iter().for_each(|h| out.extend(h.to_le_bytes()));
        self.pages.save(&mut out);
        let part = path.with_extension("part");
        fs::write(&part, out)?;
        fs::rename(&part, path)
    }
    pub fn load(path: &Path, stamp: &str, c: &Config) -> Option<Blocker> {
        let b = fs::read(path).ok()?;
        let b = b.strip_prefix(stamp.as_bytes())?;
        let n = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
        let (sites, rest) = b[4..].split_at_checked(n.checked_mul(8)?)?;
        let pages = Hide::load(rest)?;
        Some(Blocker { all: sites.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect(), pages, ..Blocker::new(&Config { on: false, ..c.clone() }).of(c) })
    }
    fn of(self, c: &Config) -> Blocker { Blocker { extra: c.extra(), paused: c.paused(), slots: c.slots, youtube: c.youtube, ..self } }

    /// Both are host names; the page's is that of the tab's own document.
    pub fn blocks(&self, request_host: &str, page_host: &str) -> bool {
        if self.all.is_empty() || request_host.is_empty() || page_host.is_empty() { return false; }
        let (request, page) = (request_host.trim_end_matches('.').to_ascii_lowercase(), page_host.trim_end_matches('.').to_ascii_lowercase());
        let on = |sites: &[String], host: &str| sites.iter().any(|s| under(host, s));
        if request == page || on(&self.paused, &page) { return false; }
        // See the rule for YouTube's test above.
        if request == "static.doubleclick.net" && YOUTUBE.iter().any(|s| under(&page, s)) { return false; }
        if under(&page, "soundcloud.com") && SOUNDCLOUD.iter().any(|s| under(&request, s)) { return true; }
        if registrable(&request) == registrable(&page) { return on(&self.extra, &request) && !on(&self.extra, &page); }
        suffix_hashes(&request, |h| self.all.binary_search(&h).is_ok())
    }

    /// Whether windows this site opens for itself are ads.
    pub fn popup(&self, to: &str, page: &str) -> bool { registrable(to) != registrable(page) && !self.is_paused(page) && self.pages.popup(to) }
    fn is_paused(&self, page: &str) -> bool { self.paused.iter().any(|s| under(page, s)) }
    /// A page asks what there is to do in it. `host` is its own, whatever it says. What to tell it, and what to run there.
    pub fn answer(&self, host: &str, json: &str) -> (Option<String>, Option<String>) {
        #[derive(serde::Deserialize)]
        struct Ask<'a> { #[serde(borrow)] shield: std::borrow::Cow<'a, str>, #[serde(default, borrow)] have: Vec<std::borrow::Cow<'a, str>> }
        let nothing = (Some(json!({"shield": 1, "last": true}).to_string()), None);
        if self.is_paused(host) { return nothing; }
        let Ok(ask) = serde_json::from_str::<Ask>(json) else { return (None, None) };
        if ask.shield == "more" {
            let css = if self.slots { self.pages.found(host, ask.have.iter().map(|s| &**s)) } else { String::new() };
            return ((!css.is_empty()).then(|| json!({"shield": 1, "css": css}).to_string()), None);
        }
        let mut page = self.pages.page(host, self.slots).unwrap_or(json!({"css": "", "steps": [], "scripts": []}));
        // With the extension these have run already.
        if ask.shield != "all" || self.youtube && YOUTUBE.iter().any(|s| under(host, s)) { page["scripts"] = json!([]); }
        let some = |k: &str| page[k].as_array().is_some_and(|a| !a.is_empty());
        let run = (some("steps") || some("scripts")).then(|| tight(&PAGE_JS.replacen("})(PAGE);", &format!("}})({});", json!({"scripts": page["scripts"], "steps": page["steps"]})), 1)));
        (Some(json!({"shield": 1, "css": page["css"], "last": !self.slots || !self.pages.general(host)}).to_string()), run)
    }
}

/// What the extension's scripts and styles do, for AddScriptToExecuteOnDocumentCreated.
pub fn script(c: &Config) -> Option<String> {
    let paused = c.paused();
    let mut js = String::new();
    if c.gpc { js += GPC_JS; }
    let mut css: Vec<(Vec<&str>, String)> = vec![];
    if c.on && c.own {
        js += &hide_js("all", &paused);
    } else if c.on && c.slots {
        css.push((vec![], SLOTS.into()));
        css.extend(SITE_SLOTS.iter().map(|(s, sel)| (s.to_vec(), hide(sel))));
    }
    if c.on && c.youtube {
        css.push((YOUTUBE.to_vec(), YOUTUBE_CSS.into()));
        js += &youtube_js(&paused);
    }
    if !css.is_empty() {
        js += &r#"(function (paused, css) {
  try {
    if (window !== top || !/^https?:$/.test(location.protocol)) return;
    var on = function (site) { return location.hostname === site || location.hostname.endsWith('.' + site); };
    if (paused.some(on)) return;
    var sheet = new CSSStyleSheet();
    sheet.replaceSync(css.filter(function (c) { return !c[0].length || c[0].some(on); }).map(function (c) { return c[1]; }).join(''));
    // Adopted, so no Content-Security-Policy applies; put back if the page sets its own.
    var put = function () {
      try { if (document.adoptedStyleSheets.indexOf(sheet) < 0) document.adoptedStyleSheets = Array.from(document.adoptedStyleSheets).concat(sheet); } catch (e) {}
    };
    put();
    document.addEventListener('DOMContentLoaded', put);
    addEventListener('load', put);
  } catch (e) {}
})(PAUSED, CSS);
"#.replace("(PAUSED, CSS)", &format!("({}, {})", json!(paused), json!(css)));
    }
    (!js.is_empty()).then_some(js)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn v(s: &[&str]) -> Vec<String> { s.iter().map(|s| s.to_string()).collect() }
    fn full() -> Config { Config { on: true, slots: true, youtube: true, gpc: true, click_ids: true, ..Default::default() } }
    fn temp(n: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("rusearch-shield-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn covers() {
        assert_eq!(covered(v(&["b.a.com", "a.com", "a.com", "xa.com", "c.b.a.com", "a-b.com", "z.a-b.com", "com.a"])), ["com.a", "a.com", "a-b.com", "xa.com"]);
        assert!(covered(vec![]).is_empty());
    }
    #[test]
    fn names() {
        assert_eq!(typed_site("https://www.Example.com:80/a?b").as_deref(), Some("example.com"));
        assert_eq!(typed_site("bücher.de").as_deref(), Some("xn--bcher-kva.de"));
        assert_eq!(typed_site("例え.jp").as_deref(), Some("xn--r8jz45g.jp"));
        assert_eq!(typed_site("localhost").as_deref(), Some("localhost"));
        for bad in ["", "a b", "*", "a..b", "-a.com", "<x>", "http://"] { assert_eq!(typed_site(bad), None, "{bad}"); }
    }
    #[test]
    fn blocker() {
        let mut c = full();
        c.paused = v(&["www.paused.com"]);
        c.extra = v(&["ads.shop.com", "social.com"]);
        c.listed = v(&["listed.net"]);
        let b = Blocker::new(&c);
        for (r, p) in [("doubleclick.net", "a.com"), ("x.y.DoubleClick.net", "a.com"), ("ads.shop.com", "www.shop.com"), ("ads.shop.com", "a.com"), ("cdn.social.com", "a.com"), ("a.listed.net", "a.com"), ("x.adswizz.com", "soundcloud.com")] {
            assert!(b.blocks(r, p), "{r} on {p}");
        }
        for (r, p) in [("notdoubleclick.net", "a.com"), ("net", "a.com"), ("doubleclick.net", "x.paused.com"), ("cdn.social.com", "www.social.com"), ("ad.doubleclick.net", "doubleclick.net"), ("static.doubleclick.net", "www.youtube.com"), ("x.adswizz.com", "a.com"), ("", "a.com"), ("shop.com", "a.com")] {
            assert!(!b.blocks(r, p), "{r} on {p}");
        }
        c.on = false;
        assert!(!Blocker::new(&c).blocks("doubleclick.net", "a.com"));
        assert_eq!(registrable("a.b.co.uk"), "b.co.uk");
        assert_eq!(registrable("a.b.com"), "b.com");
        assert_eq!(registrable("co.uk"), "co.uk");
    }
    #[test]
    fn needed_and_script() {
        let mut c = Config::default();
        assert!(!needed(&c) && script(&c).is_none());
        c.gpc = true;
        assert!(needed(&c) && script(&c).unwrap().contains("globalPrivacyControl"));
        c = full();
        c.paused = v(&["p.com"]);
        assert!(script(&c).unwrap().contains(r#"var PAUSED = ["p.com"];"#));
    }
    #[test]
    fn own_and_kept() {
        let mut l = filters::Lists::default();
        l.add("||ads.com^\n##.ad\ns.com##+js(set, a, 1)\nyoutube.com##+js(set, a, 1)\nyoutube.com##.x\n||pop.com^$popup\n/ad[0-9]/$script\n$removeparam=zz\n", true);
        let made = l.finish();
        let mut c = Config { own: true, listed: made.sites.clone(), ..full() };
        let b = Blocker::with(&c, made.hide);
        c.full = Some(Arc::new(Compiled { rules: made.rules, parts: made.parts, hide: Hide::default(), sites: vec![], count: made.count }));
        let d = temp("own");
        fs::create_dir_all(&d).unwrap();
        b.save(&d.join("b.bin"), "one").unwrap();
        assert!(Blocker::load(&d.join("b.bin"), "two", &c).is_none());
        let b = Blocker::load(&d.join("b.bin"), "one", &c).unwrap();
        assert!(b.blocks("x.ads.com", "a.com") && b.popup("pop.com", "a.com") && !b.popup("pop.com", "www.pop.com"));
        assert!(b.answer("s.com", r#"{"shield":"all"}"#).1.unwrap().contains(r#"[["set","a","1"]]"#));
        assert!(b.answer("s.com", r#"{"shield":"site"}"#).1.is_none() && b.answer("www.youtube.com", r#"{"shield":"all"}"#).1.is_none());
        assert_eq!(b.answer("www.youtube.com", r#"{"shield":"site"}"#).0.unwrap(), r#"{"css":".x{display:none!important}\n","last":false,"shield":1}"#);
        assert!(b.answer("a.com", r#"{"shield":"more","have":[".ad","\u0023b"]}"#).0.unwrap().contains(".ad{"));
        for bad in ["", "{}", r#"{"shield":1}"#, r#"{"shield":"more","have":7}"#] { assert!(b.answer("a.com", bad) == (None, None)); }
        c.paused = v(&["p.com"]);
        let r = rules(&c, &c.paused());
        let ids: HashSet<u64> = r.iter().map(|r| r["id"].as_u64().unwrap()).collect();
        assert_eq!(ids.len(), r.len());
        assert!(r.iter().any(|r| r.to_string().contains("\"zz\"") && r.to_string().contains("gclid")));
        assert!(r.iter().filter(|r| r["priority"] == BLOCK).all(|r| r.to_string().contains("p.com")));
        c.plain = true;
        assert!(rules(&c, &[]).iter().all(|r| !r.to_string().contains("ad[0-9]")));
        fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn writes_once() {
        let d = temp("w");
        let mut c = full();
        assert!(write(&d, &c).unwrap());
        assert!(!write(&d, &c).unwrap());
        fs::remove_file(d.join("rules.json")).unwrap();
        assert!(write(&d, &c).unwrap());
        c.youtube = false;
        assert!(write(&d, &c).unwrap());
        assert!(!d.join("youtube.js").exists() && !write(&d, &c).unwrap());
        c.paused = v(&["x.com"]);
        assert!(write(&d, &c).unwrap());
        fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn lists_are_kept_and_fall_back() {
        let d = temp("l");
        let (a, b) = (v(&["https://a/", "https://b/"]), v(&["https://a/"]));
        let day = Duration::from_secs(86400);
        assert!(fetch_lists(&d, &a, day, |u| Ok(if u == "https://a/" { b"||a.com^\n||b.com^".to_vec() } else { b"!\n@@||b.com^\n||c.com^".to_vec() })));
        let all = || fs::read_dir(&d).unwrap().flatten().map(|f| fs::read(f.path()).unwrap().len()).sum::<usize>();
        let had = all();
        assert!(!fetch_lists(&d, &a, day, |_| panic!("asked again")));
        assert!(!fetch_lists(&d, &a, Duration::ZERO, |_| Err("down".into())));
        assert!(!fetch_lists(&d, &a, Duration::ZERO, |_| Ok(b"<html>sign in".to_vec())));
        assert_eq!(all(), had);
        assert!(!fetch_lists(&d, &b, day, |_| panic!()));
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn big_list_is_quick() {
        let text: String = (0..200_000).map(|i| format!("0.0.0.0 s{}.host{}.example{}.com\n", i % 7, i, i % 1000)).collect();
        let t = std::time::Instant::now();
        let mut l = filters::Lists::default();
        l.add(&text, false);
        let l = l.finish().sites;
        assert_eq!(l.len(), 200_000);
        let parsed = t.elapsed();
        let mut c = full();
        c.listed = l;
        let d = temp("big");
        let t = std::time::Instant::now();
        write(&d, &c).unwrap();
        println!("parse {parsed:?}, write {:?}, rules {} KB", t.elapsed(), fs::metadata(d.join("rules.json")).unwrap().len() / 1024);
        let b = Blocker::new(&c);
        assert!(b.blocks("x.s0.host0.example0.com", "a.com"));
        fs::remove_dir_all(&d).unwrap();
    }
    /// Makes folders for the test in a real Chromium: SHIELD_OUT=dir
    #[test]
    fn export() {
        let Ok(out) = std::env::var("SHIELD_OUT") else { return };
        let mut c = full();
        c.paused = v(&["paused.test"]);
        c.extra = v(&["ads.shop.test", "social.test"]);
        c.listed = v(&["listed.test"]);
        write(&Path::new(&out).join("full"), &c).unwrap();
        fs::write(Path::new(&out).join("fallback.js"), script(&c).unwrap()).unwrap();
        c.on = false;
        write(&Path::new(&out).join("off"), &c).unwrap();
        // Rusearch's own blocker with real lists: RUSEARCH_LISTS=folder of them.
        if let Ok(dir) = std::env::var("RUSEARCH_LISTS") {
            let mut l = filters::Lists::default();
            for f in fs::read_dir(dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "txt")) { l.add(&String::from_utf8_lossy(&fs::read(f.path()).unwrap()), true); }
            let own = Config { own: true, full: Some(Arc::new(l.finish())), ..full() };
            write(&Path::new(&out).join("own"), &own).unwrap();
            let t = std::time::Instant::now();
            assert!(!write(&Path::new(&out).join("own"), &own).unwrap());
            println!("written again in {:?}", t.elapsed());
        }
        write(&Path::new(&out).join("none"), &Config { on: true, ..Default::default() }).unwrap();
    }
}
