//! The rows under the address field, its inline completion, and the tab switcher.
//! Runs on every key, over the whole history, so nothing is copied until it has won a row.

use crate::address::{self, bare, bare_host};
use crate::bookmarks::Bookmarks;
use crate::history::{Entry, History, Needle};
use crate::keys::{self, Cmd};
use crate::settings::{self, K};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RowKind { Go, Search, History, Bookmark, Tab(u32), Command(Cmd), Suggestion }

#[derive(Clone, PartialEq, Debug)]
pub struct Row { pub kind: RowKind, pub title: String, pub detail: String, pub url: String }

#[derive(Clone, Copy)]
pub struct OpenTab<'a> { pub id: u32, pub title: &'a str, pub url: &'a str }

/// Somewhere to start before there is any history. Below anything visited.
const KNOWN: &[&str] = &[
    "google.com", "mail.google.com", "drive.google.com", "calendar.google.com", "maps.google.com", "youtube.com", "github.com", "gitlab.com",
    "outlook.com", "microsoft.com", "wikipedia.org", "reddit.com", "x.com", "facebook.com", "instagram.com", "linkedin.com", "whatsapp.com",
    "discord.com", "slack.com", "notion.so", "figma.com", "stackoverflow.com", "news.ycombinator.com", "claude.ai", "chatgpt.com", "amazon.com",
    "netflix.com", "spotify.com", "twitch.tv", "pinterest.com", "vercel.com", "cloudflare.com", "npmjs.com", "crates.io", "docs.rs",
    "rust-lang.org", "developer.mozilla.org", "deepl.com", "paypal.com", "ebay.com",
];

fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

fn starts(text: &str, with: &str) -> bool { text.as_bytes().get(..with.len()).is_some_and(|t| t.eq_ignore_ascii_case(with.as_bytes())) }
fn host_end(bare: &str) -> usize { bare.find(['/', '?', '#']).unwrap_or(bare.len()) }

/// One page, however its address is spelled.
fn page(url: &str) -> String {
    let b = bare(url);
    let b = b.split('#').next().filter(|p| !p.is_empty() && !b.contains("#/")).unwrap_or(b).trim_end_matches('/');
    let e = host_end(b);
    b[..e].to_ascii_lowercase() + &b[e..]
}

struct Typed { whole: Needle, words: Vec<Needle>, long: bool }

impl Typed {
    fn new(text: &str) -> Typed {
        let t = text.trim();
        let t = if address::is_http(t) { &t[t.find("://").map_or(0, |i| i + 3)..] } else { t };
        let t = if starts(t, "www.") { &t[4..] } else { t };
        Typed { whole: Needle::new(t), words: t.split_whitespace().map(Needle::new).collect(), long: t.chars().count() >= 3 }
    }

    /// 4 the address starts with it, 3 a word of the host does, 2 every word
    /// starts a word of the title or address, 1 they are inside one. Under
    /// three letters only hosts count: "ui" is in nearly every page.
    fn fit(&self, title: &str, url: &str) -> Option<f32> {
        if self.whole.len() == 0 { return None; }
        let (b, host) = bare_host(url);
        if starts(b, self.whole.as_str()) { return Some(4.0); }
        if self.whole.find(&b[..host]) == 2 { return Some(3.0); }
        if !self.long { return None; }
        let mut worst = 2;
        for w in &self.words {
            let found = match w.find(title) { 2 => 2, f => f.max(w.find(url)) };
            if found == 0 { return None; }
            worst = worst.min(found);
        }
        Some(worst as f32)
    }
}

/// The best few, best first; the shorter address wins a tie.
struct Best<T> { most: usize, list: Vec<(f32, usize, T)> }
impl<T> Best<T> {
    /// Whether something scoring at most this could still get in.
    fn open_to(&self, score: f32) -> bool { self.list.len() < self.most || self.list.last().is_some_and(|l| score >= l.0) }
    fn offer(&mut self, score: f32, len: usize, it: T) {
        let ahead = |o: &(f32, usize, T)| score > o.0 || (score == o.0 && len < o.1);
        if self.list.len() >= self.most && !self.list.last().is_some_and(ahead) { return; }
        let at = self.list.iter().position(ahead).unwrap_or(self.list.len());
        self.list.insert(at, (score, len, it));
        self.list.truncate(self.most);
    }
}

fn command_row(cmd: Cmd) -> Row {
    Row { kind: RowKind::Command(cmd), title: keys::title(cmd).into(), detail: keys::COMMANDS[cmd as usize].3.into(), url: String::new() }
}
fn place(kind: RowKind, title: &str, url: &str) -> Row {
    let shown = address::pretty(url);
    if title.trim().is_empty() { Row { kind, title: shown, detail: String::new(), url: url.into() } }
    else { Row { kind, title: title.into(), detail: shown, url: url.into() } }
}

/// What to list for the text typed. The first is always what Enter does,
/// the inline completion included. Nothing for an empty field.
pub fn rows(typed: &str, history: &History, bookmarks: &Bookmarks, tabs: &[OpenTab], suggestions: &[String]) -> Vec<Row> {
    rows_for(typed, true, history, bookmarks, tabs, suggestions)
}

/// The same; `inline` false when the field isn't showing a completion, as
/// after Backspace, so that the first row is what was typed and no more.
pub fn rows_for(typed: &str, inline: bool, history: &History, bookmarks: &Bookmarks, tabs: &[OpenTab], suggestions: &[String]) -> Vec<Row> {
    let text = typed.trim();
    if text.is_empty() { return vec![]; }
    let most = settings::i(K::S_ROWS).max(1) as usize;
    let mut out: Vec<Row> = Vec::with_capacity(most);

    let engine = settings::s(K::ENGINE);
    let search = |words: &str| Row { kind: RowKind::Search, title: words.into(), detail: format!("Search {}", address::engine_name(&engine)), url: address::search_url(&engine, words) };
    let forced = text.strip_prefix('?').map(str::trim).filter(|w| !w.is_empty());
    let keyword = address::keyword(text);
    if let Some(words) = forced { out.push(search(words)); }
    else if let Some((site, words, url)) = keyword {
        out.push(if words.is_empty() { place(RowKind::Go, "", &url) } else { Row { kind: RowKind::Search, title: words, detail: format!("Search {site}"), url } });
    } else if let Some(d) = inline.then(|| completion(typed, history, bookmarks)).flatten() {
        out.push(place(RowKind::Go, d.title, &d.url));
        if address::url_from(text).is_none() { out.push(search(text)); }
    } else {
        out.push(match address::url_from(text) { Some(url) => place(RowKind::Go, "", &url), None => search(text) });
    }

    let asked = Typed::new(forced.unwrap_or(text));
    let room = most.saturating_sub(out.len());
    let mut seen: Vec<String> = vec![];

    if settings::b(K::S_TABS) {
        let mut best = Best { most: room.min(3), list: vec![] };
        for t in tabs.iter().filter(|t| !t.url.is_empty() && t.url != "about:blank") {
            if let Some(fit) = asked.fit(t.title, t.url) { best.offer(fit, 0, t); }
        }
        for (.., t) in best.list { seen.push(page(t.url)); out.push(place(RowKind::Tab(t.id), t.title, t.url)); }
    }

    let command = if asked.long && forced.is_none() {
        keys::COMMANDS.iter().find(|c| asked.words.iter().all(|w| w.find(c.2) == 2) && c.0 != Cmd::Reload2).map(|c| command_row(c.0))
    } else { None };
    let kept = suggestions.len().min(most / 3) + command.is_some() as usize;
    let room = most.saturating_sub(out.len() + kept);
    if room > 0 {
        // A few more than fit, as some turn out to be the same page.
        let mut best = Best { most: room + out.len() + 4, list: vec![] };
        let at = now();
        if settings::b(K::S_BOOKMARKS) {
            for b in &bookmarks.list {
                if let Some(fit) = asked.fit(&b.title, &b.url) { best.offer(fit * 5f32.ln(), b.url.len(), (RowKind::Bookmark, &*b.title, &*b.url)); }
            }
        }
        if settings::b(K::S_HISTORY) {
            let score = |fit: f32, e: &Entry| fit * (2.0 + e.weight(at)).ln();
            for e in history.newest() {
                let Some(fit) = asked.fit(&e.title, &e.url) else { continue };
                // Fading costs an exp: only for those it could matter to.
                if !best.open_to(fit * (2.0 + e.visits as f32 + 3.0 * e.typed as f32).ln()) { continue; }
                best.offer(score(fit, e), e.url.len(), (RowKind::History, &*e.title, &*e.url));
            }
            // Room left: forgive a typo, in what is recent enough to be meant.
            if best.list.len() < room && asked.words.iter().any(|w| w.as_str().chars().count() >= 4) {
                let mut f = Fuzzy::new(&asked.words);
                for e in history.newest().take(5000) {
                    if asked.fit(&e.title, &e.url).is_none() && f.near(&asked.words, &e.title, bare(&e.url)) { best.offer(score(0.5, e), e.url.len(), (RowKind::History, &*e.title, &*e.url)); }
                }
            }
        }
        let marked: Vec<String> = best.list.iter().filter(|b| b.2.0 == RowKind::Bookmark).map(|b| page(b.2.2)).collect();
        let first = if out[0].kind == RowKind::Go { page(&out[0].url) } else { String::new() };
        let mut left = room;
        for (.., (kind, title, url)) in best.list {
            let p = page(url);
            if p == first {
                if out[0].detail.is_empty() && !title.is_empty() { out[0] = place(RowKind::Go, title, &out[0].url); }
                continue;
            }
            if left == 0 || seen.contains(&p) { continue; }
            out.push(place(if marked.contains(&p) { RowKind::Bookmark } else { kind }, title, url));
            seen.push(p);
            left -= 1;
        }
    }
    out.extend(command);
    for s in suggestions {
        if out.len() >= most { break; }
        let low = s.to_lowercase();
        if out.iter().any(|r| matches!(r.kind, RowKind::Search | RowKind::Suggestion) && r.title.to_lowercase() == low) { continue; }
        out.push(Row { kind: RowKind::Suggestion, title: s.clone(), detail: String::new(), url: address::search_url(&engine, s) });
    }
    out.truncate(most);
    out
}

struct Done<'a> { full: String, url: String, title: &'a str }

/// The whole text the field could finish as: it starts with what was typed.
pub fn complete(typed: &str, history: &History, bookmarks: &Bookmarks) -> Option<String> {
    completion(typed, history, bookmarks).map(|d| d.full)
}

fn completion<'a>(typed: &str, history: &'a History, bookmarks: &'a Bookmarks) -> Option<Done<'a>> {
    if !settings::b(K::S_INLINE) || typed.is_empty() || typed.contains(char::is_whitespace) { return None; }
    let scheme = ["https://", "http://"].into_iter().find(|s| starts(typed, s));
    let rest = &typed[scheme.map_or(0, str::len)..];
    let rest = if starts(rest, "www.") { &rest[4..] } else { rest };
    if rest.is_empty() { return None; }
    let n = rest.len();
    let edge = host_end(rest);
    let at = now();
    // Only what the field, read back, takes to the same place.
    let fits = |url: &str| -> bool {
        let Some((s, _)) = url.split_once("://") else { return false };
        match scheme {
            Some(t) => t.len() == s.len() + 3 && starts(t, s),
            None => s == if address::host(url).is_some_and(address::is_local) { "http" } else { "https" },
        }
    };
    let pages = history.newest().filter(|_| settings::b(K::S_HISTORY)).map(|e| (&*e.url, &*e.title, Some(e)))
        // One letter finishes only a site you have really been to.
        .chain(bookmarks.list.iter().filter(|_| settings::b(K::S_BOOKMARKS) && n > 1).map(|b| (&*b.url, &*b.title, None)))
        .filter_map(|(url, title, e)| { let (b, host) = bare_host(url); (starts(b, &rest[..edge]) && address::is_http(url)).then(|| (url, b, host, title, e.map_or(2.0, |e| e.weight(at)))) });

    if edge == n {
        struct Site<'a> { weight: f32, origin: &'a str, title: &'a str }
        let mut sites: HashMap<(&str, bool), Site> = HashMap::new();
        for (url, b, end, title, w) in pages {
            let host = &b[..end];
            let door = matches!(&b[end..], "" | "/");
            let s = sites.entry((host, starts(url, "https"))).or_insert_with(|| Site { weight: 0.0, origin: &url[..b.as_ptr() as usize - url.as_ptr() as usize + end], title: "" });
            s.weight += w;
            if door && s.title.is_empty() { s.title = title; }
        }
        sites.retain(|_, s| fits(s.origin));
        // Typed whole: there is nothing to add.
        if sites.keys().any(|h| h.0.len() == n) { return None; }
        let best = sites.iter().max_by(|a, b| a.1.weight.total_cmp(&b.1.weight).then(b.0.0.len().cmp(&a.0.0.len())).then(b.0.cmp(a.0)));
        if let Some(((host, _), s)) = best {
            let full = format!("{typed}{}", &host[n..]);
            address::url_from(&full)?;
            return Some(Done { full, url: format!("{}/", s.origin), title: s.title });
        }
        if n < 2 || scheme == Some("http://") { return None; }
        let host = KNOWN.iter().find(|h| starts(h, rest) && h.len() > n)?;
        return Some(Done { full: format!("{typed}{}", &host[n..]), url: format!("https://{host}/"), title: "" });
    }
    if rest[edge..] == *"/" { return None; }
    // Past the host, letters mean what they are: /A isn't /a.
    let mut best: Option<(&str, &str, &str, f32)> = None;
    for p in pages.filter(|p| p.1.len() >= n && p.1.as_bytes()[edge..n] == rest.as_bytes()[edge..] && fits(p.0)).map(|p| (p.0, p.1, p.3, p.4)) {
        if p.1.len() == n || p.1[n..] == *"/" { return None; }
        if best.is_none_or(|b| p.3 > b.3 || (p.3 == b.3 && p.1.len() < b.1.len())) { best = Some(p); }
    }
    let (url, b, title, _) = best?;
    let full = format!("{typed}{}", &b[n..]);
    address::url_from(&full)?;
    Some(Done { full, url: url.into(), title })
}

/// Tabs, in the order given, and commands that answer to the query. With no
/// query: every tab, then every command.
pub fn switcher(query: &str, tabs: &[OpenTab], with_commands: bool) -> Vec<Row> {
    let asked = Typed::new(query);
    let mut f = Fuzzy::new(&asked.words);
    let q = asked.whole.as_str();
    let all = |hits: &dyn Fn(&Needle) -> u8| asked.words.iter().map(hits).min().unwrap_or(2);
    let mut found: Vec<(u8, Row)> = vec![];
    for t in tabs {
        let b = bare(t.url);
        let rank = if q.is_empty() || starts(t.title, q) || starts(b, q) { 5 } else {
            match all(&|w| w.find(t.title).max(w.find(&b[..host_end(b)]))) {
                2 => 4,
                _ => match all(&|w| w.find(t.title).max(w.find(b))) { 0 => f.near(&asked.words, t.title, b) as u8, _ => 3 },
            }
        };
        if rank > 0 { found.push((rank, place(RowKind::Tab(t.id), t.title, t.url))); }
    }
    if with_commands {
        for c in keys::COMMANDS.iter().filter(|c| c.0 != Cmd::Reload2) {
            let initials = || c.2.split(' ').filter_map(|w| w.chars().next()).flat_map(char::to_lowercase).collect::<String>();
            let rank = if q.is_empty() || starts(c.2, q) { 5 } else {
                match all(&|w| w.find(c.2)) {
                    2 => 4,
                    _ if q.len() > 1 && initials() == q => 4,
                    1 => 3,
                    _ if q.len() > 1 && c.2.split(' ').any(|w| abbreviates(q, w)) => 2,
                    _ => f.near(&asked.words, c.2, c.3) as u8,
                }
            };
            if rank > 0 { found.push((rank, command_row(c.0))); }
        }
    }
    found.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
    found.into_iter().map(|(_, r)| r).collect()
}

/// "dwn" for downloads: the letters in order, starting with the first.
fn abbreviates(typed: &str, word: &str) -> bool {
    let mut letters = word.chars().flat_map(char::to_lowercase);
    let mut typed = typed.chars();
    typed.next() == letters.next() && typed.all(|c| letters.any(|l| l == c))
}

/// Typos: a word with a letter wrong, missing or swapped still finds what it meant.
/// One in a word of four letters or more, two from eight, none in less.
struct Fuzzy { words: Vec<Vec<char>>, text: Vec<char>, rows: [Vec<usize>; 3] }

impl Fuzzy {
    fn new(words: &[Needle]) -> Fuzzy { Fuzzy { words: words.iter().map(|w| w.as_str().chars().collect()).collect(), text: vec![], rows: Default::default() } }

    /// Every word there, as typed or nearly.
    fn near(&mut self, exact: &[Needle], title: &str, address: &str) -> bool {
        if self.words.is_empty() || exact.iter().zip(&self.words).any(|(n, w)| w.len() < 4 && n.find(title) == 0 && n.find(address) == 0) { return false; }
        self.text.clear();
        for t in [title, " ", address] {
            if t.is_ascii() { self.text.extend(t.bytes().map(|b| b.to_ascii_lowercase() as char)) } else { self.text.extend(t.chars().flat_map(char::to_lowercase)) }
        }
        let Fuzzy { words, text, rows } = self;
        exact.iter().zip(words).all(|(n, w)| n.find(title) > 0 || n.find(address) > 0 || nearly(w, text, rows))
    }
}

fn nearly(typed: &[char], text: &[char], rows: &mut [Vec<usize>; 3]) -> bool {
    let allowed = match typed.len() { 0..4 => return false, 4..8 => 1, _ => 2 };
    text.split(|c| !c.is_alphanumeric()).any(|word| {
        // People rarely get the first letter wrong, beyond swapping it with the second.
        if word.len() < 2 || word.len() + allowed < typed.len() || !(word[0] == typed[0] || (word[0] == typed[1] && word[1] == typed[0])) { return false; }
        let columns = word.len().min(typed.len() + allowed);
        let word = &word[..columns];
        for r in rows.iter_mut() { r.clear(); r.resize(columns + 1, 0); }
        for (j, x) in rows[1].iter_mut().enumerate() { *x = j; }
        // Edit distance to the start of the word, where swapping two letters is one edit.
        for i in 1..=typed.len() {
            let [before, above, row] = &mut *rows;
            row[0] = i;
            let mut least = i;
            for j in 1..=columns {
                let mut best = (above[j] + 1).min(row[j - 1] + 1).min(above[j - 1] + (typed[i - 1] != word[j - 1]) as usize);
                if i > 1 && j > 1 && typed[i - 1] == word[j - 2] && typed[i - 2] == word[j - 1] { best = best.min(before[j - 2] + 1); }
                row[j] = best;
                least = least.min(best);
            }
            if least > allowed { return false; }
            rows.rotate_left(1);
        }
        rows[1].iter().any(|d| *d <= allowed)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::Bookmark;
    use serde_json::json;

    fn world() -> (History, Bookmarks) {
        let t = now() - 100;
        let e = |url: &str, title: &str, visits, typed, days: u64| Entry { url: url.into(), title: title.into(), visits, typed, last: t - days * 86400 };
        let h = History::for_test(vec![
            e("https://old.example.org/", "Old", 1, 0, 200),
            e("http://plain.com/", "Plain", 9, 0, 9),
            e("http://nas.local:5000/", "My NAS", 2, 0, 8),
            e("https://gitlab.com/", "GitLab", 3, 0, 5),
            e("https://github.com/rust-lang/rust", "rust-lang/rust: Empowering everyone", 5, 0, 2),
            e("https://github.com/rust-lang/Cargo", "The cargo thing", 2, 0, 2),
            e("https://github.com/", "GitHub", 4, 2, 1),
            e("https://www.weather.com/paris", "Prévisions Paris", 2, 0, 1),
            e("https://news.ycombinator.com/", "Hacker News", 6, 1, 0),
        ]);
        let b = |url: &str, title: &str| Bookmark { url: url.into(), title: title.into(), ..Default::default() };
        let mut marks = Bookmarks::default();
        marks.list = vec![b("https://github.com/rust-lang/rust/", "Rust repo"), b("https://doc.rust-lang.org/std/", "std docs")];
        (h, marks)
    }
    fn kinds(r: &[Row]) -> Vec<RowKind> { r.iter().map(|r| r.kind).collect() }

    #[test]
    fn completing() {
        let (h, b) = world();
        let c = |t: &str| complete(t, &h, &b);
        for (t, w) in [("g", Some("github.com")), ("Git", Some("Github.com")), ("gitl", Some("gitlab.com")), ("https://gi", Some("https://github.com")), ("www.wea", Some("www.weather.com")),
            ("github.com", None), ("github.com/", None), ("github.com/r", Some("github.com/rust-lang/rust")), ("GitHub.com/rust-lang/C", Some("GitHub.com/rust-lang/Cargo")),
            ("github.com/rust-lang/c", None), ("github.com/rust-lang/rust", None), ("nas", Some("nas.local:5000")), ("plai", None), ("http://plai", Some("http://plain.com")),
            ("git ", None), ("hello wor", None), ("", None), ("https://", None), ("d", None), ("do", Some("doc.rust-lang.org")), ("wik", Some("wikipedia.org")), ("w", Some("weather.com")), ("é", None), ("zzz", None)] {
            assert_eq!(c(t).as_deref(), w, "{t}");
        }
        settings::set(K::S_HISTORY, &json!(false)).unwrap();
        assert_eq!(c("nas"), None);
        settings::set(K::S_INLINE, &json!(false)).unwrap();
        assert_eq!(c("doc"), None);
    }
    #[test]
    fn first_row_is_what_enter_does() {
        let (h, b) = world();
        for t in ["g", "github.com", "github.com/r", "hello world", "yt cats", "? github.com", "localhost:80", "wea", "nas", "é", "https://plain.com", r"C:\x y"] {
            let r = rows(t, &h, &b, &[], &[]);
            let there = address::resolve(&complete(t, &h, &b).unwrap_or(t.into()), false);
            assert_eq!(page(&r[0].url), page(&there), "{t}");
            assert_eq!(rows_for(t, false, &h, &b, &[], &[])[0].url, address::resolve(t, false), "{t}");
        }
        assert!(rows("  ", &h, &b, &[], &["x".into()]).is_empty());
    }
    #[test]
    fn listing() {
        let (h, b) = world();
        let tabs = [OpenTab { id: 7, title: "Hacker News", url: "https://news.ycombinator.com/" }, OpenTab { id: 8, title: "", url: "about:blank" }];
        let r = rows("git", &h, &b, &tabs, &["git log".into(), "GIT".into(), "git log".into()]);
        assert_eq!((r[0].kind, &*r[0].title, &*r[0].detail, &*r[0].url), (RowKind::Go, "GitHub", "github.com", "https://github.com/"));
        assert_eq!((r[1].kind, &*r[1].title, &*r[1].detail), (RowKind::Search, "git", "Search Google"));
        assert_eq!(kinds(&r)[2..], [RowKind::Bookmark, RowKind::History, RowKind::History, RowKind::Suggestion]);
        let r = rows("hacker", &h, &b, &tabs, &[]);
        assert_eq!(kinds(&r), [RowKind::Search, RowKind::Tab(7)]);
        let r = rows("rust empowering", &h, &b, &[], &[]);
        assert_eq!((kinds(&r), &*r[1].url), (vec![RowKind::Search, RowKind::History], "https://github.com/rust-lang/rust"));
        let r = rows("hackre", &h, &b, &[], &[]);
        assert_eq!(&*r[1].title, "Hacker News");
        assert!(rows("PRÉVISIONS", &h, &b, &[], &[]).iter().any(|r| r.detail == "weather.com/paris"));
        let r = rows("downl", &h, &b, &[], &[]);
        assert_eq!(kinds(&r), [RowKind::Search, RowKind::Command(Cmd::Downloads)]);
        assert_eq!(r[1].detail, "Yours");
        assert_eq!((rows("yt a b", &h, &b, &[], &[])[0].title.as_str(), rows("yt a b", &h, &b, &[], &[])[0].detail.as_str()), ("a b", "Search youtube.com"));
        let r = rows("news.ycombinator.com", &h, &b, &[], &[]);
        assert_eq!((r.len(), &*r[0].title), (1, "Hacker News"));
        // Typed whole, the search is a key away; rows never pass the limit.
        for n in 1..=6 {
            settings::set(K::S_ROWS, &json!(n)).unwrap();
            for t in ["git", "github", "e", "news", "rust"] {
                let r = rows(t, &h, &b, &tabs, &["a".into(), "b".into(), "c".into()]);
                assert!(r.len() <= n);
                for (i, a) in r.iter().enumerate() { assert!(!r[..i].iter().any(|b| b.url == a.url && !matches!(a.kind, RowKind::Tab(_)) && !a.url.is_empty()), "{t}: {r:?}"); }
            }
        }
    }
    #[test]
    fn honours_settings() {
        let (h, b) = world();
        let tabs = [OpenTab { id: 7, title: "Rust book", url: "https://book.dev/" }];
        let has = |k: fn(&RowKind) -> bool| rows("rust", &h, &b, &tabs, &[]).iter().any(|r| k(&r.kind));
        assert!(has(|k| matches!(k, RowKind::Tab(_))) && has(|k| *k == RowKind::Bookmark) && has(|k| *k == RowKind::History));
        for k in [K::S_TABS, K::S_BOOKMARKS, K::S_HISTORY] { settings::set(k, &json!(false)).unwrap(); }
        assert!(!has(|k| matches!(k, RowKind::Tab(_))) && !has(|k| *k == RowKind::Bookmark) && !has(|k| *k == RowKind::History));
    }
    #[test]
    fn switching() {
        let tabs = [("GitHub", "https://github.com/"), ("Hacker News", "https://news.ycombinator.com/"), ("", "https://a.com/github"), ("Settings of things", "https://b.com/")];
        let tabs: Vec<OpenTab> = tabs.iter().enumerate().map(|(i, t)| OpenTab { id: i as u32, title: t.0, url: t.1 }).collect();
        let ids = |q: &str| switcher(q, &tabs, false).iter().map(|r| if let RowKind::Tab(i) = r.kind { i } else { 99 }).collect::<Vec<_>>();
        assert_eq!(ids(""), [0, 1, 2, 3]);
        assert_eq!(ids("github"), [0, 2]);
        assert_eq!(ids("news"), [1]);
        assert_eq!(ids("gihtub"), [0, 2]);
        assert_eq!(ids("ycmbinator"), [1]);
        assert!(ids("zebra").is_empty());
        assert_eq!(kinds(&switcher("settings", &tabs, true))[..2], [RowKind::Tab(3), RowKind::Command(Cmd::Settings)]);
        assert_eq!(switcher("dwnl", &tabs, true)[0].kind, RowKind::Command(Cmd::Downloads));
        assert_eq!(switcher("nt", &tabs, true)[0].kind, RowKind::Command(Cmd::NewTab));
        assert_eq!(switcher("", &tabs, true).len(), 4 + keys::COMMANDS.len() - 1);
    }
    #[test]
    fn typos() {
        let near = |t: &str, text: &str| { let w: Vec<Needle> = t.split(' ').map(Needle::new).collect(); Fuzzy::new(&w).near(&w, text, "") };
        for (a, b) in [("gihtub", "github"), ("yuotube", "youtube.com"), ("igthub", "github"), ("dcumentation", "documentation"), ("documnetatoin", "documentation"), ("caffé", "CAFÉÉ"), ("helo wrld", "hello world")] { assert!(near(a, b), "{a}"); }
        for (a, b) in [("cat", "car"), ("gihtub", "gitlab"), ("abcd", "bcde"), ("helo", "h"), ("word xyz", "word")] { assert!(!near(a, b), "{a}"); }
    }
    #[test]
    fn odd_input_never_panics() {
        let (h, b) = world();
        for t in ["www.", "w", "www.é", "http://", "https://www.", "/", "?", "#", "??", "://", "github.com/é", "%", "\u{130}", "İstanbul x", "ß", "\u{0}", "github.com/rust-lang/r\u{301}"] {
            rows(t, &h, &b, &[OpenTab { id: 1, title: "é", url: "é" }], &["É".into()]);
            complete(t, &h, &b);
            switcher(t, &[OpenTab { id: 1, title: "İé", url: "x" }], true);
        }
    }
}
