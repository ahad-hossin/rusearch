//! The ad blocker: a small extension without a line of code of its own running
//! in the background. Chromium's network stack does the blocking, so it costs
//! this process nothing. `Blocker` stands in where extensions can't run.

use crate::settings::{self, K};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

const BUILTIN: &str = include_str!("../assets/shield/domains.txt");
const SLOTS: &str = include_str!("../assets/shield/slots.css");
const YOUTUBE_CSS: &str = include_str!("../assets/shield/youtube.css");
const YOUTUBE_JS: &str = include_str!("../assets/shield/youtube.js");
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

#[derive(Default, Clone, Debug)]
pub struct Config {
    pub on: bool,
    pub slots: bool,
    pub youtube: bool,
    pub gpc: bool,
    pub click_ids: bool,
    pub paused: Vec<String>,
    pub extra: Vec<String>,
    pub listed: Vec<String>,
}

impl Config {
    /// Call on the UI thread, where the settings live. `listed` comes from `refresh`.
    pub fn from_settings(listed: Vec<String>) -> Config {
        Config {
            on: settings::b(K::SHIELD), slots: settings::b(K::SHIELD_SLOTS), youtube: settings::b(K::SHIELD_YT),
            gpc: settings::b(K::GPC), click_ids: settings::b(K::CLICK_IDS),
            paused: settings::l(K::SHIELD_OFF).to_vec(), extra: settings::l(K::SHIELD_EXTRA).to_vec(), listed,
        }
    }
    fn paused(&self) -> Vec<String> { covered(self.paused.iter().filter_map(|s| typed_site(s)).collect()) }
    fn extra(&self) -> Vec<String> { covered(self.extra.iter().filter_map(|s| typed_site(s)).collect()) }
}

pub fn needed(c: &Config) -> bool { c.on || c.gpc || c.click_ids }

// ── Names ────────────────────────────────────────────────────────────────

/// Lowercase ASCII, or None if it isn't a host name. One bad name in a rule
/// or a match pattern makes Chromium refuse the whole extension.
fn domain(s: &str) -> Option<String> {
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

fn is_ip(host: &str) -> bool { host.rsplit('.').next().is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit())) }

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

/// Whole-site rules of a hosts file, a plain list or an Adblock list.
/// Everything finer (paths, `$domain=`, hiding) is left out.
pub fn parse_list(text: &str) -> Vec<String> {
    let mut l = Lists::default();
    l.add(text);
    l.finish()
}

#[derive(Default)]
struct Lists { block: Vec<String>, allow: HashSet<String> }

impl Lists {
    fn add(&mut self, text: &str) {
        let from = self.block.len();
        let mut plain = vec![];
        let mut adblock = false;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') { continue; }
            if line.starts_with(['!', '[']) { adblock = true; continue; }
            let (rule, except) = line.strip_prefix("@@").map_or((line, false), |r| (r, true));
            if let Some(rule) = rule.strip_prefix("||") {
                adblock = true;
                let (name, options) = rule.split_once('$').unwrap_or((rule, ""));
                if !options.split(',').all(|o| matches!(o, "" | "third-party" | "3p" | "important" | "all")) { continue; }
                let Some(d) = name.strip_suffix('^').and_then(listed) else { continue };
                if except { self.allow.insert(d); } else { self.block.push(d); }
                continue;
            }
            if except { continue; }
            let line = line.split('#').next().unwrap_or("");
            let mut words = line.split_ascii_whitespace();
            let Some(first) = words.next() else { continue };
            if first.parse::<std::net::IpAddr>().is_ok() {
                self.block.extend(words.filter_map(listed));
            } else if words.next().is_none() {
                plain.extend(listed(first.trim_start_matches("*.")));
            }
        }
        // In an Adblock list a bare `banner.gif` is part of a path, not a site.
        if !adblock { self.block.append(&mut plain); }
        self.block[from..].sort_unstable();
    }
    fn finish(self) -> Vec<String> {
        let Lists { mut block, allow } = self;
        if !allow.is_empty() { block.retain(|d| !parents(d).any(|p| allow.contains(p))); }
        covered(block)
    }
}

/// The name itself, then each one above it.
fn parents(host: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(host), |h| h.split_once('.').map(|(_, r)| r))
}

fn listed(s: &str) -> Option<String> {
    let d = domain(s)?;
    let own = matches!(&*d, "localhost.localdomain" | "ip6-localhost.localdomain");
    (d.contains('.') && !own && !is_ip(&d)).then_some(d)
}

const LIST_BYTES: usize = 48 << 20;

/// Brings the lists in on a thread of its own and hands `then` their sites, on
/// that thread. A list younger than `days` isn't asked for again; one that
/// can't be fetched is used as it last was.
pub fn refresh(urls: Vec<String>, days: u32, then: impl FnOnce(Vec<String>) + Send + 'static) {
    let dir = crate::store::dir().join("lists");
    // Without a thread the lists wait for the next start; what is written already goes on blocking.
    let _ = std::thread::Builder::new().name("lists".into()).stack_size(512 << 10).spawn(move || {
        then(fetch_lists(&dir, &urls, Duration::from_secs(days as u64 * 86400), |u| crate::net::get(u, LIST_BYTES, 60_000)));
    });
}

fn fetch_lists(dir: &Path, urls: &[String], keep: Duration, get: impl Fn(&str) -> Result<Vec<u8>, String>) -> Vec<String> {
    let mut lists = Lists::default();
    let mut names = HashSet::new();
    let _ = fs::create_dir_all(dir);
    for url in urls {
        let url = url.trim();
        let name = format!("{}.txt", &hex(&Sha256::digest(url))[..24]);
        if url.is_empty() || !names.insert(name.clone()) { continue; }
        let path = dir.join(&name);
        // A date in the future counts as old.
        let fresh = fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < keep);
        let new = if fresh { None } else { get(url).ok().filter(|b| looks_like_list(b)) };
        if let Some(b) = &new {
            let part = dir.join(format!("{name}.part"));
            if fs::write(&part, b).and_then(|_| fs::rename(&part, &path)).is_err() { let _ = fs::remove_file(&part); }
        }
        if let Some(b) = new.or_else(|| fs::read(&path).ok()) { lists.add(&String::from_utf8_lossy(&b)); }
    }
    for f in fs::read_dir(dir).into_iter().flatten().flatten() {
        if !f.file_name().to_str().is_some_and(|n| names.contains(n)) { let _ = fs::remove_file(f.path()); }
    }
    lists.finish()
}

/// Not the sign-in page of a hotel's network.
fn looks_like_list(b: &[u8]) -> bool {
    let start = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b).trim_ascii_start();
    !start.is_empty() && start[0] != b'<' && start[0] != b'{' && !b[..b.len().min(4096)].contains(&0)
}

fn hex(b: &[u8]) -> String { b.iter().map(|b| format!("{b:02x}")).collect() }

// ── The extension ────────────────────────────────────────────────────────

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
        add(1, block(), json!({"requestDomains": covered(all), "domainType": "thirdParty"}), paused);
        if !extra.is_empty() {
            // ads.example.com, named by hand, goes on example.com too, but never breaks a visit to itself.
            let not: Vec<String> = covered(paused.iter().chain(&extra).cloned().collect());
            add(1, block(), json!({"requestDomains": extra, "domainType": "firstParty"}), &not);
        }
        add(1, block(), json!({"requestDomains": SOUNDCLOUD, "initiatorDomains": ["soundcloud.com"]}), paused);
        add(1, block(), json!({"urlFilter": "||api-v2.soundcloud.com/audio-ads"}), paused);
        if c.youtube {
            for path in ["/api/stats/ads", "/pagead/", "/ptracking", "/get_midroll_info", "/youtubei/v1/player/ad_break", "/pcs/activeview", "/api/stats/qoe?*adformat="] {
                add(1, block(), json!({"urlFilter": format!("||youtube.com{path}")}), paused);
            }
            add(1, block(), json!({"urlFilter": "||google.com/pagead/", "initiatorDomains": YOUTUBE}), paused);
            add(1, block(), json!({"urlFilter": "||imasdk.googleapis.com/", "initiatorDomains": YOUTUBE}), paused);
            // YouTube's test for a blocker: one line that sets a flag.
            add(2, json!({"type": "allow"}), json!({"urlFilter": "||static.doubleclick.net/instream/ad_status.js", "initiatorDomains": YOUTUBE}), &[]);
        }
        if !paused.is_empty() {
            // Also frees what the site's own frames ask for.
            add(3, json!({"type": "allowAllRequests"}), json!({"requestDomains": paused, "resourceTypes": ["main_frame"]}), &[]);
        }
    }
    if c.click_ids {
        let strip = |more: &[&str]| json!({"type": "redirect", "redirect": {"transform": {"queryTransform": {"removeParams": ([TRACKING, more].concat())}}}});
        let page = || json!({"resourceTypes": ["main_frame"], "requestMethods": ["get"]});
        let mut anywhere = page();
        if !paused.is_empty() { anywhere["excludedRequestDomains"] = json!(paused); }
        let mut shared = anywhere.clone();
        shared["requestDomains"] = json!(["youtube.com", "youtu.be", "spotify.com"]);
        add(4, strip(&[]), anywhere, &[]);
        add(5, strip(&["si"]), shared, &[]);
        // A signed address breaks when anything is taken out of it.
        let mut signed = page();
        signed["regexFilter"] = json!("[?&](x-amz-signature|x-goog-signature|signature|sig)=");
        add(6, json!({"type": "allow"}), signed, &[]);
    }
    if c.gpc {
        add(7, json!({"type": "modifyHeaders", "requestHeaders": [{"header": "Sec-GPC", "operation": "set", "value": "1"}]}), json!({"resourceTypes": EVERY}), &[]);
    }
    out
}

fn patterns<S: AsRef<str>>(sites: &[S]) -> Vec<String> {
    sites.iter().map(|s| s.as_ref()).map(|s| if is_ip(s) { format!("*://{s}/*") } else { format!("*://*.{s}/*") }).collect()
}

fn youtube_js(paused: &[String]) -> String {
    YOUTUBE_JS.replacen("var PAUSED = [];", &format!("var PAUSED = {};", json!(paused)), 1)
}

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
    if c.on && c.slots {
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
    for (name, text) in &files { fs::write(dir.join(name), text)?; }
    fs::write(&mark, hash)?;
    Ok(true)
}

// ── Without extensions ───────────────────────────────────────────────────

/// Answers for one request at a time, from eight bytes a site.
#[derive(Default)]
pub struct Blocker { all: Vec<u64>, extra: Vec<String>, paused: Vec<String> }

/// FNV-1a from the end, so one pass gives the hash of a host and all its parents.
fn suffix_hashes(host: &str, mut found: impl FnMut(u64) -> bool) -> bool {
    let mut h = 0xcbf29ce484222325u64;
    for &b in host.as_bytes().iter().rev() {
        if b == b'.' && found(h) { return true; }
        h = (h ^ b.to_ascii_lowercase() as u64).wrapping_mul(0x100000001b3);
    }
    !host.is_empty() && found(h)
}
fn whole_hash(host: &str) -> u64 {
    let mut last = 0;
    suffix_hashes(host, |h| { last = h; false });
    last
}

/// The part of a host someone can register, near enough: Chromium's list of
/// suffixes isn't ours to ask, and a wrong guess only lets a request through.
fn registrable(host: &str) -> &str {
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
        Blocker { all, extra, paused: c.paused() }
    }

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
}

/// What the extension's scripts and styles do, for AddScriptToExecuteOnDocumentCreated.
pub fn script(c: &Config) -> Option<String> {
    let paused = c.paused();
    let mut js = String::new();
    if c.gpc { js += GPC_JS; }
    let mut css: Vec<(Vec<&str>, String)> = vec![];
    if c.on && c.slots {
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
    fn hosts_file() {
        let t = "\u{feff}# hosts\r\n127.0.0.1 localhost\r\n::1 localhost ip6-localhost\r\n0.0.0.0 0.0.0.0\r\n0.0.0.0 Ads.Example.com # x\r\n0.0.0.0 a.test b.test\r\n0.0.0.0\r\n";
        assert_eq!(parse_list(t), ["ads.example.com", "a.test", "b.test"]);
    }
    #[test]
    fn plain_and_adblock() {
        assert_eq!(parse_list("one.com\n*.two.com\nsub.one.com\n\nnot a host\nünï.de\n10.0.0.1\nword\n"), ["one.com", "two.com", "xn--n-nga1b.de"]);
        let t = "[Adblock Plus 2.0]\n! t\n||ads.com^\n||3p.com^$third-party\n||img.com^$image\n||d.com^$domain=x.com\n||path.com/ads^\n||nocaret.com\nbanner.gif\nexample.com##.ad\n-ad.js\n||ok.com^\n||sub.ok.com^\n@@||ok.com^\n@@||ads.com^$script\n||wild*.com^\n";
        assert_eq!(parse_list(t), ["3p.com", "ads.com"]);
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
        let first = fetch_lists(&d, &a, day, |u| Ok(if u == "https://a/" { b"||a.com^\n||b.com^".to_vec() } else { b"!\n@@||b.com^\n||c.com^".to_vec() }));
        assert_eq!(first, ["a.com", "c.com"]);
        assert_eq!(fetch_lists(&d, &a, day, |_| panic!("asked again")), first);
        assert_eq!(fetch_lists(&d, &a, Duration::ZERO, |_| Err("down".into())), first);
        assert_eq!(fetch_lists(&d, &a, Duration::ZERO, |_| Ok(b"<html>sign in".to_vec())), first);
        assert_eq!(fetch_lists(&d, &b, day, |_| panic!()), ["a.com", "b.com"]);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        assert!(fetch_lists(&d, &[], day, |_| panic!()).is_empty());
        fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn big_list_is_quick() {
        let text: String = (0..200_000).map(|i| format!("0.0.0.0 s{}.host{}.example{}.com\n", i % 7, i, i % 1000)).collect();
        let t = std::time::Instant::now();
        let l = parse_list(&text);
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
        write(&Path::new(&out).join("none"), &Config { on: true, ..Default::default() }).unwrap();
    }
}
