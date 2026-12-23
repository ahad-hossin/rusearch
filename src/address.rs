//! What you type, turned into a place or a search. Pure text: nothing here
//! touches the disk or the network, except `from_arg`.

use crate::settings::{self, K};
use std::path::Path;

/// Where our own pages were before they had a scheme to themselves.
pub const INTERNAL_HOST: &str = "search.invalid";
pub const WAS: &str = "https://search.invalid/";
/// An address as earlier versions kept it, as it is kept now. Nothing else makes that old address ours.
pub fn moved(url: &str) -> String { url.strip_prefix(WAS).map_or_else(|| url.to_string(), |n| format!("search://{n}")) }

fn split_scheme(url: &str) -> Option<(&str, &str)> {
    let at = url.find("://")?;
    let s = &url[..at];
    (s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))).then(|| (s, &url[at + 3..]))
}

fn starts_ci(text: &str, prefix: &str) -> bool {
    text.as_bytes().get(..prefix.len()).is_some_and(|t| t.eq_ignore_ascii_case(prefix.as_bytes()))
}

fn is_web(scheme: &str) -> bool { scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") }
pub fn is_http(url: &str) -> bool { split_scheme(url).is_some_and(|(s, _)| is_web(s)) }

/// The part up to the path, and what follows it.
fn split_authority(rest: &str) -> (&str, &str) { rest.split_at(rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len())) }

/// (host, port), brackets kept on an IPv6 address.
fn host_port(authority: &str) -> (&str, Option<&str>) {
    let a = authority.rsplit_once('@').map_or(authority, |x| x.1);
    let from = if a.starts_with('[') { a.find(']').unwrap_or(0) } else { 0 };
    match a[from..].find(':') { Some(i) => (&a[..from + i], Some(&a[from + i + 1..])), None => (a, None) }
}

pub fn host(url: &str) -> Option<&str> {
    let (h, _) = host_port(split_authority(split_scheme(url)?.1).0);
    (!h.is_empty()).then_some(h)
}

fn without_www(host: &str) -> &str { if starts_ci(host, "www.") && host.len() > 4 { &host[4..] } else { host } }

/// The name a web page's site goes by everywhere in the app: lowercase, no `www.`.
pub fn site(url: &str) -> Option<String> {
    if !is_http(url) { return None; }
    let h = without_www(host(url)?).trim_end_matches('.');
    (!h.is_empty()).then(|| h.to_lowercase())
}

/// Whether a host is one of these sites, or under one.
pub fn host_in(host: &str, sites: &[String]) -> bool {
    let host = host.trim_end_matches('.').as_bytes();
    sites.iter().any(|s| {
        let s = s.trim();
        let s = split_scheme(s).map_or(s, |x| x.1);
        let s = without_www(split_authority(s).0).trim_end_matches('.').as_bytes();
        if s.is_empty() || host.len() < s.len() { return false; }
        let at = host.len() - s.len();
        host[at..].eq_ignore_ascii_case(s) && (at == 0 || host[at - 1] == b'.')
    })
}

fn ipv4(host: &str) -> Option<[u8; 4]> { host.parse::<std::net::Ipv4Addr>().ok().map(|a| a.octets()) }

/// This PC or something on its own network, where https is a failure rather than a page.
pub fn is_local(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if let Some(v6) = h.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return v6.parse::<std::net::Ipv6Addr>().is_ok_and(|a| {
            let first = a.segments()[0];
            a.is_loopback() || a.is_unspecified() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        });
    }
    if let Some([a, b, ..]) = ipv4(&h) {
        return a == 10 || a == 127 || (a, b) == (192, 168) || (a, b) == (169, 254) || (a == 172 && (16..=31).contains(&b)) || h == "0.0.0.0";
    }
    !h.contains('.') || ["localhost", "local", "lan", "home", "home.arpa", "localdomain", "internal"].iter()
        .any(|n| h.strip_suffix(n).is_some_and(|r| r.ends_with('.')))
}

fn looks_like_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") || ipv4(host).is_some() { return true; }
    let mut tld = "";
    let mut count = 0;
    for l in host.split('.') {
        if l.is_empty() || l.starts_with('-') || l.ends_with('-') || !l.chars().all(|c| c.is_alphanumeric() || c == '-' || is_mark(c)) { return false; }
        tld = l;
        count += 1;
    }
    // A dotted thing ending in digits is a version number, not a domain.
    count >= 2 && (tld.chars().count() >= 2 && tld.chars().all(|c| c.is_alphabetic() || is_mark(c)) || (starts_ci(tld, "xn--") && tld.len() > 4))
}
/// Vowel signs and the like, which Thai and Indian names can't be written without.
fn is_mark(c: char) -> bool { !c.is_ascii() && !c.is_whitespace() && !c.is_control() && matches!(c as u32, 0x300..=0x36F | 0x900..=0xDFF | 0xE00..=0xEFF) }

fn percent(text: &str, keep: impl Fn(u8) -> bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len() + 16);
    for b in text.bytes() {
        if keep(b) { out.push(b as char) } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 15) as usize] as char);
        }
    }
    out
}
fn unreserved(b: u8) -> bool { b.is_ascii_alphanumeric() || b"-._~".contains(&b) }
pub fn encode(text: &str) -> String { percent(text, unreserved) }

pub fn decode(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |at: usize| b.get(at).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => { out.push((h * 16 + l) as u8); i += 3 }
            (c, ..) => { out.push(c); i += 1 }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

fn is_drive(b: &[u8]) -> bool { b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') }

/// `C:\a b.html` or `\\server\share\x` as a file: address.
pub fn file_url(path: &str) -> Option<String> {
    let path = path.strip_prefix(r"\\?\UNC").map(|p| format!(r"\{p}")).unwrap_or_else(|| path.strip_prefix(r"\\?\").unwrap_or(path).to_string());
    let slashed = percent(&path.replace('\\', "/"), |b| unreserved(b) || b"/:()!$&'+,;=@[]".contains(&b));
    if is_drive(path.as_bytes()) { return Some(format!("file:///{slashed}")); }
    let rest = path.strip_prefix(r"\\").filter(|r| r.starts_with(|c: char| c.is_alphanumeric()))?;
    (rest.contains('\\')).then(|| format!("file:{slashed}"))
}

/// The place this names, or None when it is only words.
pub fn url_from(typed: &str) -> Option<String> {
    let mut text = typed.trim();
    // Explorer's "Copy as path" puts quotes round it.
    if let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        if is_drive(inner.as_bytes()) || inner.starts_with(r"\\") { text = inner; }
    }
    if text.is_empty() || text.contains(['\n', '\r', '\0']) { return None; }
    if let Some(end) = text.strip_prefix('%').and_then(|t| t.find('%')) {
        if text[end + 2..].starts_with(['\\', '/']) {
            if let Ok(v) = std::env::var(&text[1..end + 1]) { return file_url(&(v + &text[end + 2..])); }
        }
    }
    if is_drive(text.as_bytes()) || text.starts_with(r"\\") { return file_url(text); }

    if let Some((scheme, rest)) = split_scheme(text) {
        let s = scheme.to_ascii_lowercase();
        let (authority, tail) = split_authority(rest);
        match s.as_str() {
            "http" | "https" => { let (h, p) = host_port(authority); if h.is_empty() || !port_ok(p) { return None; } }
            "search" => if authority.is_empty() { return None },
            "file" => {}
            _ => return None,
        }
        if authority.contains(char::is_whitespace) { return None; }
        return Some(format!("{s}://{authority}{}", tail.replace(' ', "%20").replace('\t', "%09")));
    }
    if starts_ci(text, "data:") { return Some(text.replace(' ', "%20")); }
    if text.contains(char::is_whitespace) { return None; }
    if starts_ci(text, "about:") { return Some(text.to_ascii_lowercase()); }

    let (head, tail) = split_authority(text);
    if head.contains('@') || head.is_empty() { return None; }
    let (h, port) = host_port(head);
    if !port_ok(port) { return None; }
    let v6 = h.strip_prefix('[').and_then(|h| h.strip_suffix(']')).is_some_and(|h| h.parse::<std::net::Ipv6Addr>().is_ok());
    // A machine by its one-word name is taken for a place only when it is
    // written like one: nas:5000, router/.
    let machine = || h.contains(|c: char| c.is_ascii_alphabetic()) && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && (port.is_some_and(|p| p.len() >= 3 || p == "80") || (port.is_none() && tail == "/"));
    if !v6 && !looks_like_host(h) && !machine() { return None; }
    Some(format!("{}://{text}", if is_local(h) { "http" } else { "https" }))
}

fn port_ok(port: Option<&str>) -> bool { port.is_none_or(|p| p.is_empty() || (p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok())) }

/// An address handed over on the command line, where a bare name may be a file beside us.
pub fn from_arg(arg: &str) -> Option<String> {
    if split_scheme(arg).is_none() {
        let p = Path::new(arg);
        if p.is_file() {
            if let Some(u) = std::path::absolute(p).ok().and_then(|p| file_url(&p.to_string_lossy())) { return Some(u); }
        }
    }
    url_from(arg)
}

/// An address without what nobody reads: scheme, www., a lone slash.
pub fn pretty(url: &str) -> String { bare(url).to_string() }
pub(crate) fn bare(url: &str) -> &str { bare_host(url).0 }

/// The same, and how long its host is, port included. Asked of the whole
/// history on every key, so an ordinary address is read in one short pass.
pub(crate) fn bare_host(url: &str) -> (&str, usize) {
    let b = url.as_bytes();
    let from = if b.starts_with(b"https://") { 8 } else if b.starts_with(b"http://") { 7 } else { return slow_bare(url) };
    let from = if b[from..].starts_with(b"www.") && b.len() > from + 4 { from + 4 } else { from };
    let mut end = from;
    while end < b.len() && !matches!(b[end], b'/' | b'?' | b'#') {
        if b[end] == b'@' || b[end] == b'\\' { return slow_bare(url); }
        end += 1;
    }
    let to = if end + 1 == b.len() && b[end] == b'/' { end } else { b.len() };
    (&url[from..to], end - from)
}
fn slow_bare(url: &str) -> (&str, usize) {
    let b = whole_bare(url);
    (b, b.find(['/', '?', '#']).unwrap_or(b.len()))
}
fn whole_bare(url: &str) -> &str {
    let Some((scheme, rest)) = split_scheme(url).filter(|(s, _)| is_web(s) || s.eq_ignore_ascii_case("file")) else { return url };
    if scheme.eq_ignore_ascii_case("file") { return rest.strip_prefix('/').unwrap_or(rest); }
    let (authority, tail) = split_authority(rest);
    let skip = authority.rfind('@').map_or(0, |i| i + 1);
    let rest = without_www(&rest[skip..]);
    if tail == "/" { &rest[..rest.len() - 1] } else { rest }
}

/// Takes a name and password out of an address: they are never kept.
pub fn without_credentials(url: &str) -> std::borrow::Cow<'_, str> {
    if let Some((scheme, rest)) = split_scheme(url) {
        let (authority, _) = split_authority(rest);
        if let Some(at) = authority.rfind('@') { return format!("{scheme}://{}", &rest[at + 1..]).into(); }
    }
    url.into()
}

fn template(engine: &str) -> Option<&'static str> {
    Some(match engine {
        "google" => "https://www.google.com/search?q=%s",
        "duckduckgo" => "https://duckduckgo.com/?q=%s",
        "bing" => "https://www.bing.com/search?q=%s",
        "ecosia" => "https://www.ecosia.org/search?q=%s",
        "startpage" => "https://www.startpage.com/sp/search?query=%s",
        "kagi" => "https://kagi.com/search?q=%s",
        "brave" => "https://search.brave.com/search?q=%s",
        "qwant" => "https://www.qwant.com/?q=%s",
        _ => return None,
    })
}

/// A template as people bring it: with {searchTerms}, or without its https://.
/// None unless it is a web address with the words outside its host.
fn written(t: &str) -> Option<String> {
    let mut t = t.trim().replace("{searchTerms}", "%s");
    if t.is_empty() || t.contains(char::is_whitespace) { return None; }
    if !t.contains("://") { t.insert_str(0, "https://"); }
    let ok = is_http(&t) && t.contains("%s") && host(&t).is_some_and(|h| !h.contains('%'));
    ok.then_some(t)
}

fn fill(template: &str, words: &str) -> String { template.replace("%s", &encode(words.trim())) }

pub fn search_url(engine: &str, words: &str) -> String {
    if let Some(t) = template(engine) { return fill(t, words); }
    fill(&written(&settings::s(K::ENGINE_URL)).unwrap_or_else(|| "https://www.google.com/search?q=%s".into()), words)
}

pub fn engine_name(engine: &str) -> String {
    if engine == "custom" || template(engine).is_none() {
        return written(&settings::s(K::ENGINE_URL)).and_then(|t| site(&t)).unwrap_or_else(|| "Google".into());
    }
    settings::ENGINES.iter().find(|e| e.0 == engine).map_or_else(|| "Google".into(), |e| e.1.to_string())
}

/// Where to ask the engine for suggestions. None when they are turned off,
/// when the words shouldn't leave the PC, or when there is nowhere to ask.
pub fn suggest_url(words: &str) -> Option<String> {
    if !settings::b(K::SUGGEST) || !sendable(words) || keyword(words).is_some() { return None; }
    let t = match &*settings::s(K::ENGINE) {
        "google" => "https://suggestqueries.google.com/complete/search?client=firefox&q=%s",
        "duckduckgo" => "https://duckduckgo.com/ac/?q=%s&type=list",
        "bing" => "https://www.bing.com/osjson.aspx?query=%s",
        "ecosia" => "https://ac.ecosia.org/autocomplete?q=%s&type=list",
        "startpage" => "https://www.startpage.com/osuggestions?q=%s",
        "kagi" => "https://kagi.com/api/autosuggest?q=%s",
        "brave" => "https://search.brave.com/api/suggest?q=%s",
        "qwant" => "https://api.qwant.com/api/suggest/?q=%s&client=opensearch",
        _ => return written(&settings::s(K::SUGGEST_URL)).filter(|t| starts_ci(t, "https://")).map(|t| fill(&t, words)),
    };
    Some(fill(t, words))
}

/// Whether what was typed may be sent to an engine as it is typed: never an
/// address, a path, an email, or anything that reads like a key or a card.
pub fn sendable(typed: &str) -> bool {
    let text = typed.trim();
    if text.chars().count() < 2 || text.chars().count() > 80 || text.contains(['\n', '\r', '\\']) || url_from(text).is_some() { return false; }
    let mut tokens = text.split_whitespace();
    let first = tokens.next().unwrap_or("");
    if let Some((scheme, rest)) = first.split_once(':') {
        if !rest.is_empty() && scheme.starts_with(char::is_alphabetic) && scheme.chars().all(|c| c.is_alphanumeric() || "+.-".contains(c)) { return false; }
    }
    if ["/", "~", "./", "../"].iter().any(|p| first.starts_with(p)) { return false; }
    if tokens.next().is_none() && first.contains(['.', '/']) { return false; }
    // A card is as often typed in groups.
    let digits = text.chars().filter(char::is_ascii_digit).count();
    if digits >= 9 && text.chars().all(|c| c.is_ascii_digit() || " -+()".contains(c)) { return false; }
    !text.split_whitespace().any(|t| (t.contains('@') && t.contains('.')) || secret_like(t))
}

fn secret_like(t: &str) -> bool {
    let n = t.chars().count();
    let letters = t.contains(char::is_alphabetic);
    let digits = t.contains(char::is_numeric);
    (n >= 12 && letters && digits) || (n >= 9 && digits && t.chars().all(|c| c.is_numeric() || c == '-'))
        || (n >= 24 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b)))
}

/// The words in an OpenSearch answer, `["asked", ["one", "two"]]`.
pub fn parse_suggestions(data: &[u8], asked: &str) -> Vec<String> {
    // Google answers in Latin-1 when it feels like it.
    let text = match std::str::from_utf8(data) { Ok(s) => s.to_string(), Err(_) => data.iter().map(|b| *b as char).collect() };
    let Ok(serde_json::Value::Array(top)) = serde_json::from_str(text.trim_start_matches('\u{feff}')) else { return vec![] };
    let Some(words) = top.get(1).and_then(|w| w.as_array()) else { return vec![] };
    let mut seen = vec![asked.trim().to_lowercase()];
    let mut out = vec![];
    for w in words.iter().filter_map(|w| w.as_str()).map(str::trim) {
        let low = w.to_lowercase();
        if w.is_empty() || w.chars().count() > 200 || w.contains(char::is_control) || seen.contains(&low) { continue; }
        seen.push(low);
        out.push(w.to_string());
        if out.len() == 6 { break; }
    }
    out
}

/// `w rust` with a keyword `w`: (the site's name, the words, where it goes).
/// A keyword whose address has no %s is a shortcut, typed alone.
pub fn keyword(typed: &str) -> Option<(String, String, String)> {
    let typed = typed.trim();
    let (word, rest) = typed.split_once(char::is_whitespace).unwrap_or((typed, ""));
    let rest = rest.trim();
    if word.is_empty() { return None; }
    settings::l(K::KEYWORDS).iter().find_map(|line| {
        let (k, t) = line.trim().split_once(char::is_whitespace)?;
        if k.to_lowercase() != word.to_lowercase() { return None; }
        let t = t.trim();
        if rest.is_empty() {
            let url = (!t.contains("%s") && !t.contains("{searchTerms}")).then(|| url_from(t)).flatten()?;
            return Some((site(&url).unwrap_or_else(|| pretty(&url)), String::new(), url));
        }
        let t = written(t)?;
        Some((site(&t)?, rest.to_string(), fill(&t, rest)))
    })
}

/// Where Enter goes: a keyword, else an address, else a search. Shift+Enter
/// always searches, with the other engine, and so does a leading `?`.
pub fn resolve(typed: &str, shift: bool) -> String {
    let text = typed.trim();
    let engine = settings::s(if shift { K::ENGINE2 } else { K::ENGINE });
    if let Some(words) = text.strip_prefix('?').filter(|w| !w.trim().is_empty()) { return search_url(&engine, words); }
    if text.is_empty() { return "about:blank".into(); }
    if shift { return search_url(&engine, text); }
    if let Some((_, _, url)) = keyword(text) { return url; }
    url_from(text).unwrap_or_else(|| search_url(&engine, text))
}

/// Names that track and do nothing else. A parameter that might do something stays.
const TRACKING: &[&str] = &[
    "fbclid", "gclid", "gclsrc", "dclid", "gbraid", "wbraid", "msclkid", "yclid", "twclid", "ttclid", "li_fat_id",
    "mc_eid", "igshid", "igsh", "_hsenc", "_hsmi", "mkt_tok", "oly_anon_id", "oly_enc_id", "vero_id", "srsltid",
];
const SIGNED: &[&str] = &["x-amz-signature", "x-goog-signature", "signature", "sig"];

/// The address without its tracking parameters. A signed one is left whole,
/// since taking anything out would break it.
pub fn clean(url: &str) -> String {
    if !is_http(url) { return url.to_string(); }
    let (page, frag) = url.split_at(url.find('#').unwrap_or(url.len()));
    let Some((base, query)) = page.split_once('?') else { return url.to_string() };
    let names: Vec<(String, &str)> = query.split('&').map(|p| (decode(p.split('=').next().unwrap_or("")).to_ascii_lowercase(), p)).collect();
    if names.iter().any(|(n, _)| SIGNED.contains(&n.as_str())) { return url.to_string(); }
    let shares = host(url).is_some_and(|h| host_in(h, &["youtube.com".into(), "youtu.be".into(), "spotify.com".into()]));
    let kept: Vec<&str> = names.iter()
        .filter(|(n, _)| !(n.starts_with("utm_") || TRACKING.contains(&n.as_str()) || (shares && n == "si")))
        .map(|(_, p)| *p).collect();
    if kept.len() == names.len() { return url.to_string(); }
    if kept.is_empty() { format!("{base}{frag}") } else { format!("{base}?{}{frag}", kept.join("&")) }
}

/// The https address to try before this http one.
pub fn https_upgrade(url: &str) -> Option<String> {
    let (scheme, rest) = split_scheme(url)?;
    if !scheme.eq_ignore_ascii_case("http") { return None; }
    let (h, port) = host_port(split_authority(rest).0);
    if h.is_empty() || port.is_some() || is_local(h) || h.starts_with('[') || ipv4(h).is_some() || h.to_ascii_lowercase().ends_with(".test") { return None; }
    Some(format!("https://{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn is(typed: &str, want: Option<&str>) { assert_eq!(url_from(typed).as_deref(), want, "{typed}"); }

    #[test]
    fn places() {
        for (t, w) in [
            ("localhost:3000", "http://localhost:3000"), ("printer.local", "http://printer.local"), ("Umbrel.local", "http://Umbrel.local"),
            ("umbrel.lan", "http://umbrel.lan"), ("nas.home:5000", "http://nas.home:5000"), ("router.home.arpa", "http://router.home.arpa"),
            ("pi.localdomain", "http://pi.localdomain"), ("wiki.internal/x", "http://wiki.internal/x"), ("127.0.0.1:8080", "http://127.0.0.1:8080"),
            ("0.0.0.0:8080", "http://0.0.0.0:8080"), ("10.0.0.1", "http://10.0.0.1"), ("192.168.1.1", "http://192.168.1.1"),
            ("172.16.0.1", "http://172.16.0.1"), ("172.31.255.254", "http://172.31.255.254"), ("[::1]:3000", "http://[::1]:3000"),
            ("[2606:4700::1111]/x", "https://[2606:4700::1111]/x"), ("nas:5000", "http://nas:5000"), ("router/", "http://router/"),
            ("example.com", "https://example.com"), ("lan.example.com", "https://lan.example.com"), ("homework.com", "https://homework.com"),
            ("172.15.0.1", "https://172.15.0.1"), ("172.32.0.1", "https://172.32.0.1"), ("10.io", "https://10.io"), ("10.org/about", "https://10.org/about"),
            ("10.0.0.1.example.com", "https://10.0.0.1.example.com"), ("münchen.de", "https://münchen.de"), ("日本語.jp/", "https://日本語.jp/"),
            ("उदाहरण.भारत", "https://उदाहरण.भारत"), ("ตัวอย่าง.ไทย", "https://ตัวอย่าง.ไทย"), ("xn--e1afmkfd.xn--p1ai", "https://xn--e1afmkfd.xn--p1ai"),
            (" example.com/a?b=c#d ", "https://example.com/a?b=c#d"), ("HTTPS://Example.com/A", "https://Example.com/A"),
            ("https://example.com/a b", "https://example.com/a%20b"), ("http://user:pw@example.com:81/", "http://user:pw@example.com:81/"),
            ("about:blank", "about:blank"), ("search://settings", "search://settings"), ("data:text/html,<b>a b", "data:text/html,<b>a%20b"),
            ("file:///C:/x.html", "file:///C:/x.html"), (r"C:\My Files\a#1.html", "file:///C:/My%20Files/a%231.html"), ("d:/x.pdf", "file:///d:/x.pdf"),
            ("\"C:\\a b.html\"", "file:///C:/a%20b.html"), (r"\\server\share\é.txt", "file://server/share/%C3%A9.txt"), (r"C:\100%.txt", "file:///C:/100%25.txt"),
        ] { is(t, Some(w)); }
    }
    #[test]
    fn not_places() {
        for t in ["", " ", "hello world", "todo", "me@example.com", "3.14", "1.2.3", "v1.2.3", "16:9", "foo.com:bar", "example.com:99999", "a..b", "-a.com", "and/or",
            "mailto:x@y.zz", "javascript:alert(1)", "slack://open", "https://", "https:// a", "xn--e1aybc.xn--/", "example.com a", "what is node.js", "\u{200b}", "C:", r"\\", r"a\b"] { is(t, None); }
    }
    #[test]
    fn parts() {
        assert_eq!(host("https://u:p@Www.Example.com:8080/a@b"), Some("Www.Example.com"));
        assert_eq!(host("http://[::1]:80/"), Some("[::1]"));
        assert_eq!(host("https://a.com\\@b.com"), Some("a.com"));
        assert_eq!(host("file:///C:/x"), None);
        assert_eq!(host("about:blank"), None);
        assert_eq!(site("https://WWW.Example.com./x").as_deref(), Some("example.com"));
        assert_eq!(site("file://server/x"), None);
        assert_eq!(pretty("https://www.example.com/"), "example.com");
        assert_eq!(pretty("https://www.example.com/a/?q#f"), "example.com/a/?q#f");
        assert_eq!(pretty("https://u:p@example.com/x"), "example.com/x");
        assert_eq!(pretty("file:///C:/x"), "C:/x");
        assert_eq!(pretty("about:blank"), "about:blank");
        assert_eq!(without_credentials("https://u:p@example.com/x@y"), "https://example.com/x@y");
        let list = ["example.com".to_string(), "https://www.other.org/x".into(), "".into()];
        for (h, w) in [("example.com", true), ("a.EXAMPLE.com", true), ("notexample.com", false), ("com", false), ("other.org", true), ("", false)] { assert_eq!(host_in(h, &list), w, "{h}"); }
        assert!(is_local("nas") && is_local("[fe80::1]") && is_local("a.localhost") && !is_local("example.com") && !is_local("10.io") && !is_local("[2606::1]"));
        assert_eq!(decode("a%20b%zz%"), "a b%zz%");
        // Cut anywhere, nothing panics.
        let odd = "https://é@ü.com:8/%é?a=ñ&utm_é=%C3#é";
        for i in 0..=odd.len() { if let Some(t) = odd.get(..i) { url_from(t); host(t); pretty(t); clean(t); resolve(t, false); sendable(t); https_upgrade(t); } }
        for t in ["%", "%%", "%é%\\", "%TEMP%\\x y.txt", "?", "[", "[]", "]:", "@", ":", "://", "\"", "\"\""] { url_from(t); resolve(t, true); host(t); keyword(t); }
        #[cfg(windows)] assert!(url_from("%TEMP%\\x y.txt").unwrap().ends_with("/x%20y.txt"));
    }
    #[test]
    fn files_from_the_command_line() {
        let p = std::env::temp_dir().join("rusearch arg.html");
        std::fs::write(&p, "x").unwrap();
        #[cfg(windows)] assert!(from_arg(p.to_str().unwrap()).unwrap().ends_with("/rusearch%20arg.html"));
        assert_eq!(from_arg("example.com").as_deref(), Some("https://example.com"));
        std::fs::remove_file(p).unwrap();
    }
    #[test]
    fn searching() {
        assert_eq!(resolve("hello world & co", false), "https://www.google.com/search?q=hello%20world%20%26%20co");
        assert_eq!(resolve("hello world", true), "https://duckduckgo.com/?q=hello%20world");
        assert_eq!(resolve("? example.com", false), "https://www.google.com/search?q=example.com");
        assert_eq!(resolve("example.com", true), "https://duckduckgo.com/?q=example.com");
        assert_eq!(resolve("YT cats 100%s", false), "https://www.youtube.com/results?search_query=cats%20100%25s");
        assert_eq!(resolve("yt", false), "https://www.google.com/search?q=yt");
        settings::set(K::KEYWORDS, &json!(["m mail.example.com", "bad ftp://x/%s", "t example.com/?q={searchTerms}"])).unwrap();
        assert_eq!(resolve("m", false), "https://mail.example.com");
        assert_eq!(resolve("t a", false), "https://example.com/?q=a");
        assert!(resolve("bad x", false).starts_with("https://www.google.com/"));
        assert_eq!(engine_name("custom"), "Google");
        assert!(search_url("custom", "a").starts_with("https://www.google.com/"));
        settings::set(K::ENGINE_URL, &json!("www.example.com/s?q=%s&x=%s")).unwrap();
        assert_eq!(search_url("custom", "a b"), "https://www.example.com/s?q=a%20b&x=a%20b");
        assert_eq!(engine_name("custom"), "example.com");
        assert_eq!(engine_name("brave"), "Brave Search");
        settings::set(K::ENGINE_URL, &json!("https://%s.com/")).unwrap();
        assert_eq!(engine_name("custom"), "Google");
        for (e, _) in settings::ENGINES { assert!(search_url(e, "é").contains("%C3%A9"), "{e}"); }
    }
    #[test]
    fn suggesting() {
        assert_eq!(suggest_url("weather paris"), None);
        settings::set(K::SUGGEST, &json!(true)).unwrap();
        assert_eq!(suggest_url("weather paris").unwrap(), "https://suggestqueries.google.com/complete/search?client=firefox&q=weather%20paris");
        assert_eq!(suggest_url("yt cats"), None);
        settings::set(K::ENGINE, &json!("custom")).unwrap();
        assert_eq!(suggest_url("weather"), None);
        settings::set(K::SUGGEST_URL, &json!("http://example.com/?q=%s")).unwrap();
        assert_eq!(suggest_url("weather"), None);
        settings::set(K::SUGGEST_URL, &json!("https://example.com/?q=%s")).unwrap();
        assert_eq!(suggest_url("weather").unwrap(), "https://example.com/?q=weather");
        for no in ["example.com", "me@example.com hi", "/etc/x", "~/x", "../x", r"a\b", "mailto:x", "hunter2hunter2", "4111 1111 1111 1111", "4111-1111-1111-1111",
            "abcdefghijklmnopqrstuvwxyz", "foo.ba", "a/b", "x", "https://a.com/ x"] { assert!(!sendable(no), "{no}"); }
        for yes in ["weather", "what is node.js", "c++ vector", "time in tokyo", "2 + 2"] { assert!(sendable(yes), "{yes}"); }
        assert_eq!(parse_suggestions(br#"["Cat",["cat"," cats ","CATS","","dog",3,"a\nb"],[],{}]"#, "cat"), ["cats", "dog"]);
        assert_eq!(parse_suggestions(b"[\"x\",[\"caf\xe9\"]]", "x"), ["café"]);
        for bad in [&b"{}"[..], b"", b"[1]", b"[1,2]", b"<html>"] { assert!(parse_suggestions(bad, "x").is_empty()); }
    }
    #[test]
    fn cleaning_and_upgrading() {
        for (a, b) in [
            ("https://a.com/?utm_source=x&id=1&fbclid=2#h?utm_a=1", "https://a.com/?id=1#h?utm_a=1"), ("https://a.com/x?gclid=1", "https://a.com/x"),
            ("https://a.com/?UTM_Source=x", "https://a.com/"), ("https://a.com/?a=%20&b&&utm_x=1", "https://a.com/?a=%20&b&"),
            ("https://youtu.be/x?si=1&t=5", "https://youtu.be/x?t=5"), ("https://a.com/?si=1", "https://a.com/?si=1"),
            ("https://a.com/?utm_x=1&X-Amz-Signature=2", "https://a.com/?utm_x=1&X-Amz-Signature=2"), ("about:blank?utm_x=1", "about:blank?utm_x=1"),
        ] { assert_eq!(clean(a), b); }
        assert_eq!(https_upgrade("http://example.com/a").as_deref(), Some("https://example.com/a"));
        for no in ["https://example.com", "http://example.com:80/", "http://localhost/", "http://nas/", "http://1.1.1.1/", "http://10.0.0.1/", "http://a.test/", "ftp://a.com"] { assert_eq!(https_upgrade(no), None, "{no}"); }
    }
}
