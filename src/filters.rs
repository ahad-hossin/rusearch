//! Reads the filter lists uBlock Origin reads, in the syntax they are written in,
//! and turns them into two things. What concerns requests becomes rules for
//! Chromium's own network stack, which applies them with nothing of ours running.
//! What concerns pages (parts to hide, scripts to disarm) becomes `Hide`, a table
//! that is asked once for each page.

use crate::shield::{domain, is_ip, parents, registrable, whole_hash};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

// Which rule wins. An allow beats a block, an important block beats that, and the rest is shield.rs's.
// Below blocks: a change that turns out to change nothing still hides what is under it.
pub const CLEAN: u32 = 6;
const HEADER: u32 = 9;
pub const BLOCK: u32 = 10;
const REDIRECT: u32 = 11;
pub const ALLOW: u32 = 12;
pub const IMPORTANT: u32 = 13;
/// Chromium takes a thousand, and each costs time on every request.
const MOST_REGEX: usize = 900;

const TYPES: &[(&str, &str)] = &[
    ("script", "script"), ("image", "image"), ("stylesheet", "stylesheet"), ("css", "stylesheet"), ("xmlhttprequest", "xmlhttprequest"), ("xhr", "xmlhttprequest"),
    ("subdocument", "sub_frame"), ("frame", "sub_frame"), ("document", "main_frame"), ("doc", "main_frame"), ("media", "media"), ("font", "font"),
    ("ping", "ping"), ("beacon", "ping"), ("websocket", "websocket"), ("object", "object"), ("other", "other"),
];
const ALL_TYPES: &[&str] = &["main_frame", "sub_frame", "stylesheet", "script", "image", "font", "object", "xmlhttprequest", "ping", "csp_report", "media", "websocket", "other"];
/// Options that start one, for telling a `$` in an address from the one before the options.
const OPTIONS: &[&str] = &[
    "script", "image", "stylesheet", "css", "xmlhttprequest", "xhr", "subdocument", "frame", "document", "doc", "media", "font", "ping", "beacon", "websocket", "object", "other",
    "third-party", "3p", "first-party", "1p", "strict1p", "strict3p", "domain", "from", "to", "denyallow", "method", "match-case", "important", "badfilter", "all", "popup", "popunder",
    "redirect", "redirect-rule", "removeparam", "csp", "permissions", "inline-script", "inline-font", "generichide", "ghide", "elemhide", "ehide", "specifichide", "shide", "genericblock",
    "replace", "urlskip", "uritransform", "header", "ipaddress", "cname", "reason", "rewrite", "empty", "mp4", "webrtc", "top", "requestheader", "responseheader", "_",
];
/// Files of ours a request can be sent to instead, so that a page which waits for it goes on.
pub const STAND_INS: &[(&str, &str, &str)] = &[
    ("noop.js", "(function(){'use strict'})();\n", "script"),
    ("noop.txt", "", "xmlhttprequest"),
    ("noop.css", "", "stylesheet"),
    ("noop.html", "<!DOCTYPE html><title></title>\n", "sub_frame"),
    ("noop.json", "{}\n", "xmlhttprequest"),
    ("vast.xml", "<?xml version=\"1.0\"?><VAST version=\"3.0\"></VAST>\n", "xmlhttprequest"),
    ("pixel.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>\n", "image"),
    ("gpt.js", include_str!("../assets/shield/stand-ins/gpt.js"), "script"),
    ("analytics.js", include_str!("../assets/shield/stand-ins/analytics.js"), "script"),
    ("adsbygoogle.js", include_str!("../assets/shield/stand-ins/adsbygoogle.js"), "script"),
    ("apstag.js", include_str!("../assets/shield/stand-ins/apstag.js"), "script"),
];
fn stand_in(name: &str) -> Option<&'static str> {
    Some(match name.split(':').next().unwrap_or("") {
        "noop.js" | "noopjs" | "abp-resource:blank-js" => "noop.js",
        "noop.txt" | "nooptext" | "empty" => "noop.txt",
        "noop.css" | "noopcss" => "noop.css",
        "noop.html" | "noopframe" => "noop.html",
        "noop.json" | "noopjson" => "noop.json",
        n if n.starts_with("noop-vast") || n.starts_with("noopvast") || n.starts_with("noop-vmap") => "vast.xml",
        "1x1.gif" | "1x1-transparent.gif" | "2x2.png" | "2x2-transparent.png" | "3x2.png" | "32x32.png" => "pixel.svg",
        "googletagservices_gpt.js" | "googletagservices.com/gpt.js" => "gpt.js",
        "google-analytics_analytics.js" | "google-analytics.com/analytics.js" | "googletagmanager_gtm.js" | "googletagmanager.com/gtm.js" | "google-analytics_ga.js" => "analytics.js",
        "googlesyndication_adsbygoogle.js" | "googlesyndication.com/adsbygoogle.js" => "adsbygoogle.js",
        "amazon_apstag.js" => "apstag.js",
        _ => return None,
    })
}

#[derive(Default)]
struct Net {
    pattern: String,
    regex: bool,
    allow: bool,
    important: bool,
    case: bool,
    party: Option<bool>,
    types: BTreeSet<&'static str>,
    not_types: BTreeSet<&'static str>,
    popup: bool,
    from: Vec<String>,
    not_from: Vec<String>,
    to: Vec<String>,
    not_to: Vec<String>,
    methods: Vec<String>,
    not_methods: Vec<String>,
    instead: Option<&'static str>,
    /// `redirect-rule`: only of what another rule stops.
    only_instead: bool,
    drop_param: Option<String>,
    header: Option<(&'static str, String)>,
    /// `@@…$ghide` and the like: said of a site, not of a request.
    hiding: Option<Quiet>,
    key: String,
}
#[derive(Clone, Copy, PartialEq)]
enum Quiet { Generic, All }

/// How much of the lists went in, for Settings.
#[derive(Default, Clone, Debug)]
pub struct Count { pub requests: usize, pub pages: usize, pub skipped: usize }

#[derive(Default)]
pub struct Lists { net: Vec<Net>, bad: HashSet<String>, hide: HideMaker, pub count: Count }

pub struct Compiled { pub rules: Vec<Value>, pub parts: Vec<Part>, pub hide: Hide, pub sites: Vec<String>, pub count: Count }

impl Lists {
    /// `trusted` lists may use what could do harm in the wrong hands.
    pub fn add(&mut self, text: &str, trusted: bool) {
        let mut plain = vec![];
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('!') { continue; }
            if line.starts_with('[') && line.ends_with(']') { continue; }
            if let Some((sites, except, body)) = page_rule(line) {
                if self.hide.add(sites, except, body, trusted) { self.count.pages += 1 } else { self.count.skipped += 1 }
                continue;
            }
            if line.starts_with('#') { continue; }
            let mut words = line.split('#').next().unwrap_or("").split_ascii_whitespace();
            let first = words.next().unwrap_or("");
            if first.parse::<std::net::IpAddr>().is_ok() {
                for w in words { if let Some(d) = site(w) { self.net.push(whole(d)); self.count.requests += 1 } }
                continue;
            }
            // A bare name is a site, as it is for uBlock Origin.
            if !line.contains(['/', '$', '^', '|', ' ', '=', '&', '?', '@']) && line.contains('.') {
                let name = line.trim_start_matches("*.");
                if !name.starts_with(['.', '-', '_']) && !name.ends_with(['.', '-', '_']) { plain.push(name.to_string()); continue; }
            }
            match request_rule(line) {
                Some((n, bad)) => { if bad { self.bad.insert(n.key); } else { self.net.push(n) } self.count.requests += 1 }
                None => self.count.skipped += 1,
            }
        }
        for p in plain {
            match site(&p) { Some(d) => { self.net.push(whole(d)); self.count.requests += 1 } None => self.count.skipped += 1 }
        }
    }

    pub fn finish(mut self) -> Compiled {
        // Chromium changes an address once, by one rule, so what is dropped everywhere is dropped by all of them.
        let (mut cuts, mut everywhere) = (BTreeMap::<String, (Map<String, Value>, BTreeSet<String>)>::new(), BTreeSet::new());
        let bad = std::mem::take(&mut self.bad);
        let mut merged: BTreeMap<String, (u32, Value, Map<String, Value>, Vec<String>)> = BTreeMap::new();
        let mut rules = vec![];
        let mut sites = vec![];
        let mut allowed = HashSet::new();
        let mut regexes = 0;
        let stopped: HashSet<String> = self.net.iter().filter(|n| !n.allow && !n.only_instead && !n.regex && n.from.is_empty() && n.drop_param.is_none() && n.header.is_none() && !(n.popup && n.types.is_empty())).map(|n| n.pattern.clone()).collect();
        for mut n in self.net {
            if bad.contains(&n.key) { continue; }
            let host = whole_site(&n.pattern).filter(|_| !n.regex);
            if n.only_instead && !stopped.contains(&n.pattern) {
                // Chromium can't ask whether another rule matched. An address inside a site that is
                // stopped is one; and for all of a page's requests, those to the best known ad servers.
                let to = n.pattern.strip_prefix("||").map(|p| &p[..p.find(['/', '^', '*', '?']).unwrap_or(p.len())]);
                match to {
                    Some(h) if !n.regex && parents(h).any(|p| stopped.contains(&format!("||{p}^"))) => {}
                    None if n.pattern.is_empty() && n.to.is_empty() && !n.from.is_empty() => n.to = crate::shield::best_known(),
                    _ => continue,
                }
            }
            if let Some(q) = n.hiding {
                if let Some(h) = &host { self.hide.quiet(h, q) } else if n.pattern.is_empty() { for h in &n.from { self.hide.quiet(h, q) } }
                if n.types.is_empty() { continue; }
            }
            if n.popup && !n.allow { if let Some(h) = &host { if n.from.is_empty() { self.hide.popups.push(whole_hash(h)) } } }
            if n.popup && n.types.is_empty() { continue; }
            let simple = n.types.is_empty() && n.not_types.is_empty() && n.from.is_empty() && n.to.is_empty() && n.not_to.is_empty() && n.methods.is_empty() && n.instead.is_none() && n.drop_param.is_none() && n.header.is_none();
            if let Some(h) = host.as_ref().filter(|_| simple && n.party != Some(false)) { if n.allow { allowed.insert(h.clone()); } else if n.not_from.is_empty() { sites.push(h.clone()); } }
            if n.regex { if regexes >= MOST_REGEX { continue; } regexes += 1 }

            let mut c = Map::new();
            let mut to = n.to.clone();
            if n.regex { c.insert("regexFilter".into(), json!(n.pattern)); }
            else if let Some(h) = host.filter(|_| to.is_empty()) { to.push(h) }
            else if !n.pattern.is_empty() { c.insert("urlFilter".into(), json!(n.pattern)); }
            // Chromium's own default is to mind the case no longer, but it was the other way once.
            if !n.pattern.is_empty() && (n.regex || c.contains_key("urlFilter")) { c.insert("isUrlFilterCaseSensitive".into(), json!(n.case)); }
            let whole_page = n.allow && n.types.contains("main_frame") && n.types.len() == 1;
            if !n.types.is_empty() { c.insert("resourceTypes".into(), json!(n.types)); }
            else if n.drop_param.is_some() { c.insert("resourceTypes".into(), json!(["main_frame", "sub_frame", "xmlhttprequest"])); }
            else if n.header.is_some() { c.insert("resourceTypes".into(), json!(["main_frame", "sub_frame"])); }
            else if !n.not_types.is_empty() { let mut t = n.not_types.clone(); t.insert("main_frame"); c.insert("excludedResourceTypes".into(), json!(t)); }
            if let Some(third) = n.party { c.insert("domainType".into(), json!(if third { "thirdParty" } else { "firstParty" })); }
            for (k, v) in [("initiatorDomains", &n.from), ("excludedInitiatorDomains", &n.not_from), ("excludedRequestDomains", &n.not_to), ("requestMethods", &n.methods), ("excludedRequestMethods", &n.not_methods)] {
                if !v.is_empty() { c.insert(k.into(), json!(v.iter().collect::<BTreeSet<_>>())); }
            }
            if let Some(p) = n.drop_param {
                if n.pattern.is_empty() && c.len() == 1 && to.is_empty() { everywhere.insert(p); continue; }
                if !to.is_empty() { c.insert("requestDomains".into(), json!(crate::shield::covered(to))); }
                cuts.entry(Value::Object(c.clone()).to_string()).or_insert_with(|| (c, BTreeSet::new())).1.insert(p);
                continue;
            }
            if c.is_empty() && to.is_empty() { continue; }
            let up = if n.important { IMPORTANT - BLOCK } else { 0 };
            let (priority, action) = if whole_page { (ALLOW + up, json!({"type": "allowAllRequests"})) }
                else if n.allow { (ALLOW + up, json!({"type": "allow"})) }
                else if let Some((h, v)) = &n.header { (HEADER, json!({"type": "modifyHeaders", "responseHeaders": [{"header": h, "operation": "append", "value": v}]})) }
                else if let Some(f) = n.instead { (REDIRECT + up, json!({"type": "redirect", "redirect": {"extensionPath": format!("/{f}")}})) }
                else { (BLOCK + up, json!({"type": "block"})) };
            // Everything that differs only in the site it is about is one rule.
            let key = format!("{priority}{action}{}{}", !to.is_empty() && n.to.is_empty(), Value::Object(c.clone()));
            merged.entry(key).or_insert_with(|| (priority, action, c, vec![])).3.extend(to);
        }
        for (_, (priority, action, mut c, to)) in merged {
            if !to.is_empty() { c.insert("requestDomains".into(), json!(crate::shield::covered(to))); }
            rules.push(json!({"priority": priority, "action": action, "condition": c}));
        }
        for (c, mut p) in cuts.into_values() {
            p.extend(everywhere.iter().cloned());
            rules.push(json!({"priority": CLEAN + 1, "action": {"type": "redirect", "redirect": {"transform": {"queryTransform": {"removeParams": p}}}}, "condition": c}));
        }
        if !everywhere.is_empty() { rules.push(json!({"priority": CLEAN, "action": {"type": "redirect", "redirect": {"transform": {"queryTransform": {"removeParams": everywhere}}}}, "condition": {"resourceTypes": ["main_frame", "sub_frame", "xmlhttprequest"]}})) }
        sites.retain(|d| !parents(d).any(|p| allowed.contains(p)));
        Compiled { rules, parts: self.hide.files(), hide: self.hide.finish(), sites: crate::shield::covered(sites), count: self.count }
    }
}

fn site(s: &str) -> Option<String> {
    let d = domain(s)?;
    (d.contains('.') && !d.contains("localdomain") && !is_ip(&d)).then_some(d)
}
fn whole(d: String) -> Net { Net { key: format!("||{d}^"), pattern: format!("||{d}^"), ..Default::default() } }
/// `||name^` and nothing else.
fn whole_site(p: &str) -> Option<String> { site(p.strip_prefix("||")?.trim_end_matches('*').strip_suffix('^')?) }

fn split_options(s: &str) -> Vec<&str> {
    let (mut out, mut from) = (vec![], 0);
    let b = s.as_bytes();
    for i in 0..b.len() {
        // A comma inside a value such as /a{1,2}/ isn't followed by an option.
        if b[i] == b',' && (i == 0 || b[i - 1] != b'\\') && known(&s[i + 1..]) { out.push(&s[from..i]); from = i + 1; }
    }
    out.push(&s[from..]);
    out
}
fn known(s: &str) -> bool {
    let s = s.trim_start_matches('~');
    let end = s.find(['=', ',']).unwrap_or(s.len());
    OPTIONS.contains(&&s[..end]) || (end > 0 && s[..end].bytes().all(|b| b == b'_'))
}

/// None for what Chromium's rules can't say. The flag: it takes another rule back.
fn request_rule(line: &str) -> Option<(Net, bool)> {
    let (rule, allow) = line.strip_prefix("@@").map_or((line, false), |r| (r, true));
    let marks = || rule.match_indices('$').map(|(i, _)| i).filter(|i| known(&rule[i + 1..]));
    // A `$` can be part of an expression, whose end is a slash.
    let at = marks().find(|i| rule.starts_with('/') && *i > 2 && rule[..*i].ends_with('/')).or_else(|| if rule.len() > 2 && rule.starts_with('/') && rule.ends_with('/') && !rule.contains("$replace=") && !rule.contains(",replace=") { None } else { marks().next() });
    let (pattern, options) = at.map_or((rule, ""), |i| (&rule[..i], &rule[i + 1..]));
    let mut n = Net { allow, ..Default::default() };
    let mut bad = false;
    let mut names = vec![];
    let mut dropped = false;
    for o in split_options(options) {
        if o.is_empty() || o.bytes().all(|b| b == b'_') { continue; }
        if o == "badfilter" { bad = true; continue; }
        names.push(o);
        let (o, not) = o.strip_prefix('~').map_or((o, false), |o| (o, true));
        let (name, value) = o.split_once('=').unwrap_or((o, ""));
        if let Some((_, t)) = TYPES.iter().find(|(x, _)| *x == name) { if not { n.not_types.insert(t); } else { n.types.insert(t); } continue; }
        match name {
            "third-party" | "3p" | "strict3p" => n.party = Some(!not),
            "first-party" | "1p" | "strict1p" => n.party = Some(not),
            "important" => n.important = true,
            "match-case" => n.case = true,
            "all" => { n.types.extend(ALL_TYPES.iter().copied()); n.popup = true; }
            "popup" | "popunder" => { if not { continue; } n.popup = true }
            "domain" | "from" | "to" | "denyallow" => {
                for d in value.split('|') {
                    let (d, not) = d.strip_prefix('~').map_or((d, false), |d| (d, true));
                    // `name.*` and patterns: Chromium's rules know only whole names.
                    let Some(d) = domain(d).filter(|d| d.contains('.') || d == "localhost") else { dropped |= !not; continue };
                    match (name, not) { ("domain" | "from", false) => &mut n.from, ("domain" | "from", true) => &mut n.not_from, ("to", false) => &mut n.to, _ => &mut n.not_to }.push(d);
                }
                if matches!(name, "domain" | "from") && dropped && n.from.is_empty() || name == "to" && dropped && n.to.is_empty() { return None; }
            }
            "method" => for m in value.split('|') {
                let (m, not) = m.strip_prefix('~').map_or((m, false), |m| (m, true));
                let m = m.to_ascii_lowercase();
                if !matches!(&*m, "connect" | "delete" | "get" | "head" | "options" | "patch" | "post" | "put") { return None; }
                if not { n.not_methods.push(m) } else { n.methods.push(m) }
            },
            "redirect" | "redirect-rule" if allow => return None,
            "redirect" => n.instead = stand_in(value),
            "redirect-rule" => { n.instead = Some(stand_in(value)?); n.only_instead = true }
            "empty" => n.instead = Some("noop.txt"),
            "removeparam" if !allow && !value.is_empty() && !value.starts_with(['/', '~']) => n.drop_param = Some(value.into()),
            "csp" if !allow && fits(value) => n.header = Some(("content-security-policy", value.into())),
            "permissions" if !allow && fits(value) => n.header = Some(("permissions-policy", value.replace('|', ", "))),
            "inline-script" if !allow => n.header = Some(("content-security-policy", "script-src 'self' 'unsafe-eval' * blob: data:".into())),
            "generichide" | "ghide" if allow => n.hiding = Some(Quiet::Generic),
            "elemhide" | "ehide" | "specifichide" | "shide" if allow => n.hiding = Some(Quiet::All),
            // A shop's link through a tracker: stopping the page would leave nowhere to go.
            "reason" => { n.types.remove("main_frame"); if n.types.is_empty() { return None; } }
            _ => return None,
        }
    }
    names.sort_unstable();
    n.key = format!("{}{pattern}${}", if allow { "@@" } else { "" }, names.join(",")).trim_end_matches('$').to_string();
    if bad { return Some((n, true)); }
    if n.popup && n.types.is_empty() && allow { return None; }
    let p = pattern;
    if p.len() > 2 && p.starts_with('/') && p.ends_with('/') {
        let r = &p[1..p.len() - 1];
        // What Chromium's matcher hasn't got: looking around, and back.
        let back = r.as_bytes().windows(2).any(|w| w[0] == b'\\' && (b'1'..=b'9').contains(&w[1]));
        if !r.is_ascii() || r.replace("(?:", "").replace("(?i)", "").contains("(?") || back || r.len() > 600 || repeats(r) > 1000 { return None; }
        n.regex = true;
        n.pattern = r.into();
        return Some((n, false));
    }
    let mut p = p.to_string();
    while p.ends_with('*') && !p.ends_with("^*") { p.pop(); }
    let p = if p.starts_with("||") { p } else { p.trim_start_matches('*').to_string() };
    if !p.is_ascii() || p.starts_with("||*") || p.contains(' ') || matches!(&*p, "||" | "|" | "^") { return None; }
    // Alone, a word or two would stop half the web.
    let narrowed = !n.from.is_empty() || !n.to.is_empty() || n.header.is_some() || n.drop_param.is_some() || n.hiding.is_some();
    if p.trim_matches(['|', '*', '^']).len() < 3 && !narrowed { return None; }
    n.pattern = if n.case { p } else { p.to_ascii_lowercase() };
    Some((n, false))
}
fn fits(v: &str) -> bool { !v.is_empty() && v.bytes().all(|b| (0x20..0x7f).contains(&b)) && !v.contains("report-") }
/// The most a counted repeat asks for: over a thousand, and Chromium turns the whole set of rules down.
fn repeats(r: &str) -> u32 {
    r.split('{').skip(1).filter_map(|x| x.split_once('}')).filter_map(|(x, _)| x.rsplit(',').find(|n| !n.is_empty())?.parse().ok()).max().unwrap_or(0)
}

/// `sites##body` in its many forms: sites, whether it is an exception, and the body.
fn page_rule(line: &str) -> Option<(&str, bool, &str)> {
    let i = line.find('#')?;
    let rest = &line[i..];
    let (except, body) = [("##", false), ("#@#", true), ("#?#", false), ("#@?#", true)].iter().find_map(|(m, e)| rest.strip_prefix(m).map(|b| (*e, b)))?;
    let sites = &line[..i];
    if body.is_empty() || body.starts_with([' ', '#']) && sites.is_empty() && !body.starts_with('#') || sites.contains(['/', '|', '$', '=', '^', '(', ' ']) { return None; }
    Some((sites, except, body))
}

// ── Pages ────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind { Css, Style, Steps, Script }
const KINDS: [Kind; 4] = [Kind::Css, Kind::Style, Kind::Steps, Kind::Script];

#[derive(Default)]
struct HideMaker {
    index: HashMap<String, u32>,
    all: Vec<(Kind, Box<str>)>,
    on: Vec<(u64, u32)>,
    off: Vec<(u64, u32)>,
    everywhere: HashSet<u32>,
    nowhere: HashSet<u32>,
    generic_off: Vec<u64>,
    all_off: Vec<u64>,
    popups: Vec<u64>,
    /// By name, for the files: a number, or -1 less it for an exception.
    named: BTreeMap<String, Vec<i32>>,
}

/// What to do to which page. Sites are looked up, not run through, and everything is a few
/// plain arrays: small in memory, and written to disk and read back as they are.
#[derive(Default)]
pub struct Hide {
    text: String,
    /// Where each text ends, and its kind in the top two bits.
    ends: Vec<u32>,
    /// A site in two halves, and a text for it.
    on: Vec<[u32; 3]>,
    off: Vec<[u32; 3]>,
    /// By the class or id without which a selector can't match; those with neither apply to every page.
    keyed: Vec<[u32; 2]>,
    loose: Vec<u32>,
    generic_off: Vec<[u32; 2]>,
    all_off: Vec<[u32; 2]>,
    popups: Vec<[u32; 2]>,
}

/// A file for the sites whose names begin a certain way.
pub struct Part { pub globs: Vec<String>, pub data: String }
struct Site<'a> { name: &'a str, size: usize }
/// Each file costs every page process nine kilobytes whether it is used or not, so there are few.
const PART: usize = 240 << 10;
/// What follows a dot in nearly every address: a file that began with these would load everywhere.
const COMMON: &[&str] = &["com", "org", "net", "www", "html", "co"];

/// `all` begins the same way for `n` letters. Neighbours share a file until it is full.
fn split<'a, 'b>(all: &'b [Site<'a>], n: usize, out: &mut Vec<(Vec<&'a str>, Vec<&'b Site<'a>>)>) {
    for group in all.chunk_by(|a, b| a.name.as_bytes().get(n) == b.name.as_bytes().get(n)) {
        let start = &group[0].name[..(n + 1).min(group[0].name.len())];
        let size = |g: &[&Site]| g.iter().map(|s| s.size).sum::<usize>();
        let group_size = group.iter().map(|s| s.size).sum::<usize>();
        let all_the_same = group.iter().all(|s| s.name == group[0].name);
        if !all_the_same && (group_size > PART / 3 || COMMON.iter().any(|c| c.starts_with(start))) { split(group, n + 1, out); continue; }
        if out.last().is_none_or(|(_, s)| size(s) + group_size > PART) { out.push((vec![], vec![])) }
        if let Some((starts, sites)) = out.last_mut() {
            // `google.*` is on every google.
            starts.push(start.trim_end_matches('*'));
            sites.extend(group);
        }
    }
}

/// Names scriptlets go by, and the one ours has.
const SCRIPTS: &[(&str, &[&str])] = &[
    ("set", &["set-constant", "trusted-set", "trusted-set-constant"]), ("aopr", &["abort-on-property-read"]), ("aopw", &["abort-on-property-write"]), ("acs", &["abort-current-script", "abort-current-inline-script", "acis"]),
    ("aost", &["abort-on-stack-trace"]), ("aeld", &["addEventListener-defuser", "prevent-addEventListener"]), ("nostif", &["no-setTimeout-if", "prevent-setTimeout", "setTimeout-defuser"]), ("nosiif", &["no-setInterval-if", "prevent-setInterval", "setInterval-defuser"]),
    ("nano-stb", &["nano-setTimeout-booster", "adjust-setTimeout"]), ("nano-sib", &["nano-setInterval-booster", "adjust-setInterval"]), ("norafif", &["no-requestAnimationFrame-if", "prevent-requestAnimationFrame"]),
    ("no-fetch-if", &["prevent-fetch", "trusted-prevent-fetch"]), ("no-xhr-if", &["prevent-xhr", "trusted-prevent-xhr"]), ("json-prune", &[]), ("json-prune-fetch-response", &[]), ("json-prune-xhr-response", &[]),
    ("nowoif", &["window.open-defuser", "prevent-window-open", "no-window-open-if"]), ("noeval-if", &["prevent-eval-if"]), ("noeval", &["silent-noeval"]), ("rmnt", &["remove-node-text"]), ("rpnt", &["replace-node-text", "trusted-rpnt", "trusted-replace-node-text"]),
    ("ra", &["remove-attr"]), ("rc", &["remove-class"]), ("sa", &["set-attr", "trusted-set-attr"]), ("set-cookie", &["trusted-set-cookie", "set-cookie-reload"]), ("remove-cookie", &["cookie-remover"]),
    ("set-local-storage-item", &["trusted-set-local-storage-item"]), ("set-session-storage-item", &["trusted-set-session-storage-item"]), ("href-sanitizer", &[]), ("nowebrtc", &[]), ("disable-newtab-links", &[]),
    ("window.name-defuser", &["window-name-defuser"]), ("refresh-defuser", &["prevent-refresh"]), ("nobab", &["bab-defuser", "prevent-bab"]), ("nofab", &["fuckadblock.js-3.2.0"]), ("popads-dummy", &["popads.net", "prevent-popads-net"]),
    ("trusted-click-element", &[]), ("alert-buster", &[]), ("trusted-suppress-native-method", &[]), ("trusted-replace-argument", &[]), ("close-window", &["window-close-if"]),
];

/// `name, a, b` as a list, or None for one we haven't got. Which of the arguments mean what is the script's business.
fn script_call(s: &str, trusted: bool) -> Option<String> {
    let mut args = vec![];
    let (mut cur, mut quote, mut b) = (String::new(), None, s.chars().peekable());
    while let Some(c) = b.next() {
        match c {
            '\\' if b.peek() == Some(&',') => { cur.push(','); b.next(); }
            ',' if quote.is_none() => { args.push(std::mem::take(&mut cur)); }
            '\'' | '"' | '`' if quote == Some(c) && b.clone().find(|x| *x != ' ').is_none_or(|x| x == ',') => { quote = None; cur.push(c) }
            '\'' | '"' | '`' if quote.is_none() && cur.trim().is_empty() && closes(&b.clone().collect::<String>(), c) => { quote = Some(c); cur.push(c) }
            c => cur.push(c),
        }
    }
    args.push(cur);
    let mut args: Vec<String> = args.iter().map(|a| {
        let a = a.trim();
        ['\'', '"', '`'].iter().find_map(|q| a.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(a).to_string()
    }).collect();
    let name = args[0].strip_suffix(".js").unwrap_or(&args[0]).to_string();
    if name.starts_with("trusted-") && !trusted { return None; }
    args[0] = SCRIPTS.iter().find(|(n, also)| *n == name || also.contains(&&*name) || also.contains(&&*args[0]))?.0.to_string();
    Some(json!(args).to_string())
}
fn closes(rest: &str, q: char) -> bool { rest.match_indices(q).any(|(i, _)| { let r = rest[i + 1..].trim_start(); r.is_empty() || r.starts_with(',') }) }

const STEPS: &[&str] = &[":has-text(", ":-abp-contains(", ":upward(", ":remove(", ":remove-attr(", ":remove-class(", ":others(", ":matches-path(", ":matches-css(", ":matches-css-before(", ":matches-css-after(", ":xpath(", ":matches-attr(", ":matches-media(", ":min-text-length(", ":watch-attr("];
const STRANGE: &[&str] = &[":shadow(", ":matches-prop(", ":-abp-properties(", ":if(", ":if-not(", ":contains("];

fn entry(body: &str, trusted: bool) -> Option<(Kind, String)> {
    if let Some(s) = body.strip_prefix("+js(").and_then(|s| s.strip_suffix(')')) { return Some((Kind::Script, script_call(s, trusted)?)); }
    if body.starts_with(['^', '+']) || STRANGE.iter().any(|s| body.contains(s)) { return None; }
    let body = body.replace(":-abp-has(", ":has(").replace(":-abp-contains(", ":has-text(");
    if STEPS.iter().any(|s| body.contains(s)) { return Some((Kind::Steps, body)); }
    if let Some((sel, css)) = body.strip_suffix(')').and_then(|b| b.rsplit_once(":style(")) {
        // Nothing that leaves the rule, and nothing that fetches.
        return (!sel.is_empty() && !css.contains(['{', '}', '\\']) && !css.contains("url(") && !css.contains("/*")).then(|| (Kind::Style, format!("{sel}{{{css}}}")));
    }
    if body.contains(['{', '}']) || body.contains("/*") { return None; }
    Some((Kind::Css, body))
}

impl HideMaker {
    fn add(&mut self, sites: &str, except: bool, body: &str, trusted: bool) -> bool {
        let every_script = except && body == "+js()";
        let Some((kind, text)) = (if every_script { Some((Kind::Script, "*".into())) } else { entry(body, trusted) }) else { return false };
        let next = self.all.len() as u32;
        let id = *self.index.entry(format!("{}{text}", kind as u8)).or_insert(next);
        if id == next { self.all.push((kind, text.into())); }
        let (mut some, mut lost) = (false, false);
        for s in sites.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (s, not) = s.strip_prefix('~').map_or((s, false), |s| (s, true));
            let name = match s.strip_suffix(".*") { Some(n) => domain(n).map(|n| n + ".*"), None if s == "*" => { continue } None => domain(s) };
            let Some(name) = name else { lost |= !not; continue };
            some |= !not;
            // An exception to an exception is the rule itself.
            if not && except { continue; }
            let off = not || except;
            if off { &mut self.off } else { &mut self.on }.push((whole_hash(&name), id));
            self.named.entry(name).or_default().push(if off { -1 - id as i32 } else { id as i32 });
        }
        if !some && !lost { if except { self.nowhere.insert(id); } else if kind != Kind::Script { self.everywhere.insert(id); } }
        some || !lost
    }
    fn quiet(&mut self, host: &str, q: Quiet) {
 if q == Quiet::Generic { &mut self.generic_off } else { &mut self.all_off }.push(whole_hash(host)) }
    /// The scripts, which must run before a page's own, in files that Chromium loads only where they
    /// may matter. Any of them may be the only one, so each has its exceptions with it.
    fn files(&self) -> Vec<Part> {
        let script = |i: i32| self.all[if i < 0 { -1 - i } else { i } as usize].0 == Kind::Script;
        let named: BTreeMap<&str, Vec<i32>> = self.named.iter().map(|(n, ids)| (&**n, ids.iter().copied().filter(|i| script(*i) && (*i < 0 || !self.nowhere.contains(&(*i as u32)))).collect::<Vec<_>>())).filter(|(_, v)| !v.is_empty()).collect();
        let excused: Vec<(&str, &Vec<i32>)> = named.iter().filter(|(_, v)| v.iter().any(|i| *i < 0)).map(|(n, v)| (*n, v)).collect();
        let mut sites: Vec<Site> = named.iter().filter(|(_, v)| v.iter().any(|i| *i >= 0)).map(|(name, ids)| {
            let size = ids.iter().map(|i| self.all[if *i < 0 { -1 - *i } else { *i } as usize].1.len() + 5).sum::<usize>() + name.len() + 5;
            Site { name, size }
        }).collect();
        sites.sort_unstable_by_key(|s| s.name);
        let mut groups = vec![];
        split(&sites, 0, &mut groups);
        groups.into_iter().map(|(starts, sites)| {
            let (mut texts, mut at) = (vec![], HashMap::new());
            let mut table: BTreeMap<&str, Vec<i32>> = sites.iter().map(|s| (s.name, named[s.name].clone())).collect();
            let bare = |s: &'_ str| s.trim_end_matches(".*").to_string();
            for (n, ids) in &excused {
                let near = sites.iter().any(|s| { let s = bare(s.name); let n = bare(n); parents(&n).any(|p| p == s) || parents(&s).any(|p| p == n) || n.starts_with(&format!("{s}.")) || n.contains(&format!(".{s}.")) });
                if near { table.entry(n).or_insert_with(|| ids.iter().copied().filter(|i| *i < 0).collect()); }
            }
            let table: Map<String, Value> = table.into_iter().map(|(n, ids)| (n.to_string(), json!(ids.iter().map(|i| {
                let id = if *i < 0 { -1 - *i } else { *i };
                let k = *at.entry(id).or_insert_with(|| { texts.push(if &*self.all[id as usize].1 == "*" { json!(["*"]) } else { serde_json::from_str(&self.all[id as usize].1).unwrap_or_default() }); texts.len() as i32 - 1 });
                if *i < 0 { -1 - k } else { k }
            }).collect::<Vec<_>>()))).collect();
            Part { globs: starts.iter().flat_map(|s| [format!("*://{s}*"), format!("*.{s}*")]).collect(), data: format!("{},{}", Value::Array(texts), Value::Object(table)) }
        }).collect()
    }
    fn finish(mut self) -> Hide {
        let (mut keyed, mut loose) = (vec![], vec![]);
        for id in self.everywhere {
            if self.nowhere.contains(&id) { continue; }
            match key_of(&self.all[id as usize].1).filter(|_| self.all[id as usize].0 != Kind::Steps) { Some(k) => keyed.push((name_hash(k), id)), None => loose.push(id) }
        }
        self.on.retain(|(_, id)| !self.nowhere.contains(id));
        fn tidy<T: Ord>(v: &mut Vec<T>) { v.sort_unstable(); v.dedup(); v.shrink_to_fit(); }
        for v in [&mut self.on, &mut self.off] { tidy(v) }
        for v in [&mut self.generic_off, &mut self.all_off, &mut self.popups] { tidy(v) }
        tidy(&mut keyed);
        tidy(&mut loose);
        let (mut text, mut ends) = (String::new(), vec![]);
        for (k, s) in &self.all { text += s; ends.push(text.len() as u32 | (*k as u32) << 30) }
        text.shrink_to_fit();
        let sites = |v: &[(u64, u32)]| v.iter().map(|(h, i)| [(h >> 32) as u32, *h as u32, *i]).collect();
        let only = |v: &[u64]| v.iter().map(|h| [(h >> 32) as u32, *h as u32]).collect();
        Hide { text, ends, on: sites(&self.on), off: sites(&self.off), keyed: keyed.iter().map(|(a, b)| [*a, *b]).collect(), loose, generic_off: only(&self.generic_off), all_off: only(&self.all_off), popups: only(&self.popups) }
    }
}

/// `.name` or `#name` the selector's own start needs; only for one selector, not a list of them.
fn key_of(sel: &str) -> Option<&str> {
    let start = sel.split([' ', '>', '+', '~', ':', '[', '{']).next()?;
    if sel.contains(',') { return None; }
    let i = start.find(['.', '#'])?;
    let rest = &start[i + 1..];
    let end = rest.find(['.', '#']).unwrap_or(rest.len());
    let name = &rest[..end];
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then(|| &start[i..i + 1 + end])
}
/// FNV-1a, as whole_hash is, over `.name` or `#name`.
fn name_hash(s: &str) -> u32 { s.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193)) }

fn halves(h: u64) -> [u32; 2] { [(h >> 32) as u32, h as u32] }
fn under(v: &[[u32; 3]], h: u64) -> impl Iterator<Item = u32> + '_ {
    let h = halves(h);
    let from = v.partition_point(|x| [x[0], x[1]] < h);
    v[from..].iter().take_while(move |x| [x[0], x[1]] == h).map(|x| x[2])
}

/// A site's names as rules may give them: itself and all above it, and each with `.*` for its end.
fn names(host: &str) -> Vec<u64> {
    let mut out: Vec<u64> = parents(host).filter(|p| p.contains('.') || *p == host).map(whole_hash).collect();
    let reg = registrable(host);
    if let Some((_, end)) = reg.split_once('.') {
        let bare = &host[..host.len() - end.len() - 1];
        out.extend(parents(bare).map(|p| whole_hash(&format!("{p}.*"))));
    }
    out
}

impl Hide {
    fn get(&self, i: u32) -> (u32, &str) {
        let at = |i: usize| (self.ends[i] & 0x3fff_ffff) as usize;
        (self.ends[i as usize] >> 30, &self.text[if i == 0 { 0 } else { at(i as usize - 1) }..at(i as usize)])
    }
    pub fn popup(&self, host: &str) -> bool { parents(host).any(|p| self.popups.binary_search(&halves(whole_hash(p))).is_ok()) }
    fn quiet(v: &[[u32; 2]], n: &[u64]) -> bool { n.iter().any(|h| v.binary_search(&halves(*h)).is_ok()) }

    pub fn save(&self, out: &mut Vec<u8>) {
        let mut put = |v: &[u32]| { out.extend((v.len() as u32).to_le_bytes()); v.iter().for_each(|x| out.extend(x.to_le_bytes())) };
        for v in [&self.ends, &self.loose] { put(v) }
        for v in [&self.on, &self.off] { put(v.as_flattened()) }
        for v in [&self.keyed, &self.generic_off, &self.all_off, &self.popups] { put(v.as_flattened()) }
        out.extend(self.text.as_bytes());
    }
    /// None if it isn't what `save` wrote.
    pub fn load(mut b: &[u8]) -> Option<Hide> {
        fn take<const N: usize>(b: &mut &[u8]) -> Option<Vec<[u32; N]>> {
            let n = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
            let (v, rest) = b[4..].split_at_checked(n.checked_mul(4)?)?;
            *b = rest;
            (n % N == 0).then(|| v.chunks_exact(4 * N).map(|c| std::array::from_fn(|i| u32::from_le_bytes(c[i * 4..][..4].try_into().unwrap()))).collect())
        }
        let one = |v: Vec<[u32; 1]>| v.into_iter().map(|[x]| x).collect::<Vec<_>>();
        let h = Hide { ends: one(take(&mut b)?), loose: one(take(&mut b)?), on: take(&mut b)?, off: take(&mut b)?, keyed: take(&mut b)?, generic_off: take(&mut b)?, all_off: take(&mut b)?, popups: take(&mut b)?, text: String::from_utf8(b.to_vec()).ok()? };
        let n = h.ends.len() as u32;
        let mut last = 0;
        let whole = h.ends.iter().all(|e| { let e = (e & 0x3fff_ffff) as usize; let ok = e >= last && h.text.is_char_boundary(e); last = e; ok }) && last == h.text.len();
        (whole && h.loose.iter().chain(h.on.iter().chain(&h.off).map(|x| &x[2])).chain(h.keyed.iter().map(|x| &x[1])).all(|i| *i < n)).then_some(h)
    }

    /// For a page of this site: styles, steps and scripts, as JSON. None when there is nothing to do.
    pub fn page(&self, host: &str, hiding: bool) -> Option<Value> {
        let host = host.to_ascii_lowercase();
        let n = names(&host);
        if self.ends.is_empty() { return None; }
        let off: HashSet<u32> = n.iter().flat_map(|h| under(&self.off, *h)).collect();
        let no_script = off.iter().any(|i| self.get(*i) == (Kind::Script as u32, "*"));
        let mut mine: Vec<u32> = n.iter().flat_map(|h| under(&self.on, *h)).filter(|i| !off.contains(i)).collect();
        let hiding = hiding && !Self::quiet(&self.all_off, &n);
        let generic = hiding && !Self::quiet(&self.generic_off, &n);
        if generic { mine.extend(self.loose.iter().filter(|i| !off.contains(i))) }
        mine.sort_unstable();
        mine.dedup();
        let (mut css, mut steps, mut scripts) = (String::new(), vec![], vec![]);
        for i in mine {
            let (k, t) = self.get(i);
            match KINDS[k as usize] {
                Kind::Script if !no_script => scripts.push(serde_json::from_str::<Value>(t).unwrap_or_default()),
                Kind::Css if hiding => { css += t; css += "{display:none!important}\n" }
                Kind::Style if hiding => { css += t; css.push('\n') }
                Kind::Steps if hiding => steps.push(t),
                _ => {}
            }
        }
        (!css.is_empty() || !steps.is_empty() || !scripts.is_empty()).then(|| json!({"css": css, "steps": steps, "scripts": scripts}))
    }

    /// Whether what goes for every site goes for this one.
    pub fn general(&self, host: &str) -> bool { let n = names(&host.to_ascii_lowercase()); !Self::quiet(&self.generic_off, &n) && !Self::quiet(&self.all_off, &n) }
    /// Styles for the classes (`.a`) and ids (`#a`) a page turned out to have.
    pub fn found<'a>(&self, host: &str, have: impl Iterator<Item = &'a str>) -> String {
        let n = names(&host.to_ascii_lowercase());
        if Self::quiet(&self.generic_off, &n) || Self::quiet(&self.all_off, &n) { return String::new(); }
        let mut css = String::new();
        for k in have {
            let h = name_hash(k);
            let from = self.keyed.partition_point(|x| x[0] < h);
            for [_, id] in self.keyed[from..].iter().take_while(|x| x[0] == h) {
                let (kind, t) = self.get(*id);
                if key_of(t) != Some(k) || n.iter().any(|h| self.off.binary_search(&[(h >> 32) as u32, *h as u32, *id]).is_ok()) { continue; }
                css += t;
                css += if kind == Kind::Style as u32 { "\n" } else { "{display:none!important}\n" };
            }
        }
        css
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn made(t: &str) -> Compiled { let mut l = Lists::default(); l.add(t, true); l.finish() }
    fn css(h: &Hide, host: &str) -> String { h.page(host, true).map(|p| p["css"].as_str().unwrap().replace("{display:none!important}\n", ";")).unwrap_or_default() }

    #[test]
    fn requests() {
        let c = made("||ads.com^\n||more.net^\n/banner/*/img^$image,third-party\n@@||ads.com/ok.js$script,domain=a.com|~b.a.com\n||x.com^$important\n||y.com/$badfilter\n||y.com/\n");
        let r = |k: &str| c.rules.iter().find(|r| r.to_string().contains(k)).cloned().unwrap_or_default();
        assert_eq!(r("more.net")["condition"], json!({"requestDomains": ["ads.com", "more.net"]}));
        assert_eq!(r("banner"), json!({"priority": 10, "action": {"type": "block"}, "condition": {"urlFilter": "/banner/*/img^", "isUrlFilterCaseSensitive": false, "resourceTypes": ["image"], "domainType": "thirdParty"}}));
        assert_eq!(r("ok.js")["condition"]["initiatorDomains"], json!(["a.com"]));
        assert_eq!(r("ok.js")["priority"], 12);
        assert_eq!(r("x.com")["priority"], 13);
        assert_eq!(r("y.com"), Value::Null);
        assert_eq!(c.sites, ["ads.com", "x.com", "more.net"]);
    }
    #[test]
    fn options() {
        let one = |t: &str| made(t).rules;
        assert!(one("/a(?!b)/").is_empty() && one("/(x)\\1/").is_empty(), "Chromium can't look around");
        assert_eq!(one("/^https?:\\/\\/a{1,2}$/$script,3p")[0]["condition"]["regexFilter"], "^https?:\\/\\/a{1,2}$");
        assert_eq!(one("||g.com/gpt.js$script,redirect=googletagservices_gpt.js:5")[0]["action"]["redirect"]["extensionPath"], "/gpt.js");
        assert_eq!(one("||g.com/a.js$script,redirect=unknown.js")[0]["action"]["type"], "block");
        assert_eq!(one("||a.com^$removeparam=utm")[0]["action"]["redirect"]["transform"]["queryTransform"]["removeParams"], json!(["utm"]));
        assert!(one("/a.min.js$xhr,replace=/b{1\\,2}/").is_empty());
        assert!(one("*$script,domain=only.*").is_empty(), "or it would be for every site");
        assert!(one("ab").is_empty() && one("||a.com^$replace=/x/y/").is_empty());
        assert_eq!(one("@@||a.com^$document")[0]["action"]["type"], "allowAllRequests");
        assert_eq!(one("||a.com/x$y^$image")[0]["condition"]["urlFilter"], "||a.com/x$y^");
        assert_eq!(one("0.0.0.0 h.com\n127.0.0.1 localhost\nplain.org\n")[0]["condition"]["requestDomains"], json!(["h.com", "plain.org"]));
        assert_eq!(one("||z.com^$popup").len(), 0);
        assert!(made("||z.com^$popup").hide.popup("a.z.com"));
    }
    #[test]
    fn hiding() {
        let h = made("##.ad\n##.box > .ad2\n###top\n##a[href*=\"ad\"]\nx.com##.mine\nx.com,~y.x.com##.not-y\n~z.com##.but-z\nx.com#@#.ad\n@@||quiet.com^$ghide\nquiet.com##.own\ngoogle.*##.g\n#@#.never\n##.never\nb.com##.a:style(top: 0)\nb.com##.p:has-text(Ad)\nb.com##^script\n").hide;
        assert_eq!(css(&h, "x.com"), "a[href*=\"ad\"];.mine;.not-y;");
        assert_eq!(css(&h, "y.x.com"), "a[href*=\"ad\"];.mine;");
        assert_eq!(css(&h, "quiet.com"), ".own;");
        assert_eq!(css(&h, "www.google.co.uk"), "a[href*=\"ad\"];.g;");
        assert!(css(&h, "b.com").contains(".a{top: 0}"));
        assert_eq!(h.page("b.com", true).unwrap()["steps"], json!([".p:has-text(Ad)"]));
        assert_eq!(h.found("a.com", [".ad", "#top", ".box", ".never", ".but-z"].into_iter()).matches('{').count(), 4);
        assert_eq!(h.found("x.com", [".ad"].into_iter()), "");
        assert_eq!(h.found("z.com", [".but-z"].into_iter()), "");
        assert_eq!(h.found("quiet.com", [".ad"].into_iter()), "");
        assert!(h.page("quiet.com", false).is_none());
    }
    #[test]
    fn scripts() {
        let h = made("a.com##+js(set-constant, x.y, false)\na.com##+js(nostif, /a\\,b/, 100)\na.com##+js(unknown-thing, 1)\nb.a.com#@#+js(set, x.y, false)\nc.a.com#@#+js()\na.com##+js(rpnt, script, 'a, b', c)\n").hide;
        assert_eq!(h.page("a.com", true).unwrap()["scripts"], json!([["set", "x.y", "false"], ["nostif", "/a,b/", "100"], ["rpnt", "script", "a, b", "c"]]));
        assert_eq!(h.page("b.a.com", false).unwrap()["scripts"].as_array().unwrap().len(), 2);
        assert!(h.page("c.a.com", false).is_none());
        let mut l = Lists::default();
        l.add("a.com##+js(trusted-set, x, y)", false);
        assert!(l.finish().hide.page("a.com", false).is_none());
    }
    /// The real lists: RUSEARCH_LISTS=folder of them. Writes what Chromium would get beside them, for trying there.
    #[test]
    #[ignore]
    fn whole_lists() {
        let dir = std::path::PathBuf::from(std::env::var("RUSEARCH_LISTS").unwrap());
        let mut l = Lists::default();
        let at = std::time::Instant::now();
        for f in std::fs::read_dir(&dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "txt")) { l.add(&String::from_utf8_lossy(&std::fs::read(f.path()).unwrap()), true); }
        let read = at.elapsed();
        let c = l.finish();
        println!("read {read:?}, all {:?}; {:?}; {} rules, {} sites", at.elapsed(), c.count, c.rules.len(), c.sites.len());
        let h = &c.hide;
        println!("parts: {} of {} bytes, longest {}, {} globs", c.parts.len(), c.parts.iter().map(|p| p.data.len()).sum::<usize>(), c.parts.iter().map(|p| p.data.len()).max().unwrap_or(0), c.parts.iter().map(|p| p.globs.len()).sum::<usize>());
        for u in ["https://www.youtube.com/", "https://www.nytimes.com/a.html", "https://example.com/", "https://www.google.co.uk/"] {
            let hit: Vec<usize> = c.parts.iter().filter(|p| p.globs.iter().any(|g| { let g = &g[1..g.len() - 1]; u.contains(g) })).map(|p| p.data.len()).collect();
            println!("{u}: loads {hit:?}");
        }
        println!("hide: {} texts of {} bytes, on {} off {} keyed {} loose {}", h.ends.len(), h.text.len(), h.on.len(), h.off.len(), h.keyed.len(), h.loose.len());
        for s in ["www.youtube.com", "www.nytimes.com", "example.com", "www.google.com"] {
            let at = std::time::Instant::now();
            let p = h.page(s, true).unwrap_or_default();
            println!("{s}: {:?}, {} bytes, {} scripts, {} steps", at.elapsed(), p.to_string().len(), p["scripts"].as_array().map_or(0, |a| a.len()), p["steps"].as_array().map_or(0, |a| a.len()));
        }
        let rules: Vec<Value> = c.rules.iter().enumerate().map(|(i, r)| { let mut r = r.clone(); r["id"] = json!(i + 1); r }).collect();
        std::fs::write(dir.join("rules.json"), Value::Array(rules).to_string()).unwrap();
    }
    #[test]
    fn kept_on_disk() {
        let h = made("##.ad\na.com##.b\na.com#@#.ad\na.com##+js(set, x, 1)\n##[c]\n||p.com^$popup").hide;
        let mut b = vec![];
        h.save(&mut b);
        let again = Hide::load(&b).unwrap();
        assert_eq!(again.page("a.com", true), h.page("a.com", true));
        assert_eq!(again.found("b.com", [".ad"].into_iter()), ".ad{display:none!important}\n");
        assert!(again.popup("x.p.com") && again.general("b.com"));
        for n in 0..b.len() { let _ = Hide::load(&b[..n]); }
    }
    #[test]
    fn odd_lines() {
        for t in ["", "$", "@@", "||", "##", "#@#", "/", "//", "$$$", "a##", "||^", "|", "*", "é##.x", "x$domain=", "##+js(", "##+js()", "a.com##+js(')", "/$/", "$domain=a.com", "a.com##:style()", "\u{feff}", "^$popup"] { let _ = made(t); }
    }
}
