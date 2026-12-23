//! Where you have been. Entries are kept oldest first in one vector, so the
//! newest are at its end, and nothing is stored twice: finding a page is a
//! scan, which at this size takes less than a page's first packet.
//!
//! `history.log` holds one record a line, tab-separated:
//! `v last typed url title` a visit, `t url title` a new title,
//! `e last visits typed url title` an entry as it stood when compacted.
//! Forgetting rewrites the file, so what is forgotten is gone from it.

use crate::address;
use crate::settings::{self, K};
use crate::{profiles, store};
use std::collections::HashMap;
use std::fmt::Write;

const LONGEST_URL: usize = 4096;
const LONGEST_TITLE: usize = 300;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub url: Box<str>,
    pub title: Box<str>,
    pub visits: u32,
    pub typed: u32,
    /// unix seconds
    pub last: u64,
}

impl Entry {
    /// How much it is worth now: visits, fading over a month.
    pub fn weight(&self, now: u64) -> f32 {
        (self.visits as f32 + 3.0 * self.typed as f32) * (-(now.saturating_sub(self.last) as f32) / (30.0 * 86400.0)).exp()
    }
}

#[derive(Default)]
pub struct History {
    list: Vec<Entry>,
    /// Records in the file.
    lines: usize,
    /// "" for one that was never read, which is never written either.
    file: String,
    /// A page that keeps changing its title, and how often it has in a row.
    ticking: (usize, u32),
}

fn one_line(s: &str, most: usize) -> String {
    let mut out = String::with_capacity(s.len().min(most));
    for w in s.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()) {
        if !out.is_empty() { out.push(' '); }
        out.push_str(w);
        if out.len() > most { break; }
    }
    let mut end = out.len().min(most);
    while !out.is_char_boundary(end) { end -= 1; }
    out.truncate(end);
    out
}

/// The address a page is kept under: no password, no place within the page
/// (unless the page is an app that uses it as a path). None if never kept.
fn key(url: &str) -> Option<String> {
    let scheme = url.split_once("://")?.0;
    if !["http", "https", "file"].iter().any(|s| scheme.eq_ignore_ascii_case(s)) { return None; }
    if url.len() > LONGEST_URL || url.contains(|c: char| c.is_whitespace() || c.is_control()) || address::host(url) == Some(address::INTERNAL_HOST) { return None; }
    let page = match url.find('#') { Some(i) if !url[i + 1..].starts_with(['/', '!']) => &url[..i], _ => url };
    Some(address::without_credentials(page).into_owned())
}

impl History {
    /// The history of the first profile, which is "", or of another.
    pub fn load(profile: &str) -> History { profiles::file("history", "log", profile).map_or_else(History::default, |f| History::load_from(&f)) }

    fn load_from(file: &str) -> History {
        let mut h = History { list: vec![], lines: 0, file: file.into(), ticking: (0, 0) };
        let data = match store::look(file) {
            Ok(Some(d)) => d,
            Ok(None) => return h,
            // There, and held by another program: with no name nothing is written, so nothing is lost.
            Err(_) => { h.file.clear(); return h }
        };
        // What follows the last line end was cut short.
        let whole = memchr::memrchr(b'\n', &data).map_or(0, |i| i + 1);
        let most = memchr::memchr_iter(b'\n', &data[..whole]).count();
        let mut at: HashMap<&str, usize> = HashMap::with_capacity(most);
        h.list.reserve(most);
        for line in data[..whole].split(|b| *b == b'\n') {
            if line.is_empty() { continue; }
            h.lines += 1;
            let Ok(line) = std::str::from_utf8(line) else { continue };
            let mut f = line.split('\t');
            let kind = f.next().unwrap_or("");
            let (last, visits, typed) = match kind {
                "t" => (0, 0, 0),
                "v" => { let (Some(l), Some(t)) = (num(f.next()), num(f.next())) else { continue }; (l, 1, t as u32) }
                "e" => { let (Some(l), Some(v), Some(t)) = (num(f.next()), num(f.next()), num(f.next())) else { continue }; (l, v as u32, t as u32) }
                _ => continue,
            };
            let (Some(url), Some(title), None) = (f.next(), f.next(), f.next()) else { continue };
            if url.is_empty() { continue; }
            match at.get(url) {
                Some(&i) => {
                    let e = &mut h.list[i];
                    e.visits = e.visits.saturating_add(visits);
                    e.typed = e.typed.saturating_add(typed);
                    e.last = e.last.max(last);
                    if !title.is_empty() && *e.title != *title { e.title = title.into(); }
                }
                None if kind == "t" => {}
                None => { at.insert(url, h.list.len()); h.list.push(Entry { url: url.into(), title: title.into(), visits, typed, last }); }
            }
        }
        h.list.sort_by_key(|e| e.last);
        h.list.shrink_to_fit();
        if whole != data.len() || h.wasteful() { h.rewrite(); }
        h
    }

    fn wasteful(&self) -> bool { self.lines > self.list.len() * 2 + 2000 }

    fn rewrite(&mut self) {
        let mut out = String::with_capacity(self.list.iter().map(|e| e.url.len() + e.title.len() + 24).sum());
        for e in &self.list { let _ = writeln!(out, "e\t{}\t{}\t{}\t{}\t{}", e.last, e.visits, e.typed, e.url, e.title); }
        self.lines = self.list.len();
        if self.file.is_empty() { return; }
        if out.is_empty() { store::remove(&self.file) } else { store::write(&self.file, out.into_bytes()) }
    }

    fn log(&mut self, line: String) {
        self.lines += 1;
        if self.wasteful() { self.rewrite() } else if !self.file.is_empty() { store::append(&self.file, line.into_bytes()) }
    }

    fn find(&self, key: &str) -> Option<usize> { self.list.iter().rposition(|e| *e.url == *key) }

    pub fn visit(&mut self, url: &str, title: &str, typed: bool, now: u64) {
        if !settings::b(K::KEEP_HISTORY) { return; }
        let Some(key) = key(url) else { return };
        let title = one_line(title, LONGEST_TITLE);
        let line = format!("v\t{now}\t{}\t{key}\t{title}\n", typed as u8);
        let mut e = match self.find(&key) {
            Some(i) => self.list.remove(i),
            None => Entry { url: key.into(), title: "".into(), visits: 0, typed: 0, last: now },
        };
        e.visits = e.visits.saturating_add(1);
        e.typed = e.typed.saturating_add(typed as u32);
        e.last = e.last.max(now);
        if !title.is_empty() { e.title = title.into(); }
        // The clock may have been put back.
        let at = self.list.iter().rposition(|o| o.last <= e.last).map_or(0, |i| i + 1);
        self.list.insert(at, e);
        self.ticking = (at, 0);
        self.log(line);
    }

    /// A page's title, which often comes after the visit. Only for pages already here.
    pub fn set_title(&mut self, url: &str, title: &str) {
        let title = one_line(title, LONGEST_TITLE);
        if title.is_empty() { return; }
        let Some(key) = key(url) else { return };
        let Some(i) = self.find(&key) else { return };
        if *self.list[i].title == *title { return; }
        let line = format!("t\t{key}\t{title}\n");
        self.list[i].title = title.into();
        // A title that counts seconds isn't worth a write each: the next
        // compaction will have it.
        self.ticking = if self.ticking.0 == i { (i, self.ticking.1 + 1) } else { (i, 1) };
        if self.ticking.1 <= 5 { self.log(line); }
    }

    /// Newest first; every word must be in the title or the address.
    pub fn search(&self, q: &str, limit: usize, skip: usize) -> Vec<&Entry> {
        let words: Vec<Needle> = q.split_whitespace().map(Needle::new).collect();
        self.list.iter().rev()
            .filter(|e| words.iter().all(|w| w.find(&e.title) > 0 || w.find(&e.url) > 0))
            .skip(skip).take(limit).collect()
    }

    pub fn remove(&mut self, url: &str) {
        let key = key(url);
        self.drop_where(|e| *e.url == *url || key.as_deref() == Some(&*e.url));
    }

    /// Everything, or what was last visited at or after `since`.
    pub fn clear(&mut self, since: Option<u64>) { self.drop_where(|e| since.is_none_or(|t| e.last >= t)) }

    /// Forgets what is older than so many days. 0 keeps everything.
    pub fn prune(&mut self, days: u32, now: u64) {
        if days == 0 { return; }
        let oldest = now.saturating_sub(days as u64 * 86400);
        self.drop_where(|e| e.last < oldest);
    }

    fn drop_where(&mut self, gone: impl Fn(&Entry) -> bool) {
        let had = self.list.len();
        self.list.retain(|e| !gone(e));
        if self.list.len() == had { return; }
        self.list.shrink_to_fit();
        self.ticking = (0, 0);
        self.rewrite();
    }

    /// The sites visited most, by their front door.
    pub fn top_sites(&self, n: usize) -> Vec<(String, String)> {
        struct Site<'a> { weight: f32, origin: &'a str, title: &'a str }
        let now = self.list.last().map_or(0, |e| e.last);
        let mut sites: HashMap<&str, Site> = HashMap::new();
        for e in self.list.iter().rev() {
            if !address::is_http(&e.url) { continue; }
            let (bare, host) = address::bare_host(&e.url);
            // What follows the scheme (and www.) up to the path's start.
            let end = bare.as_ptr() as usize - e.url.as_ptr() as usize + host;
            let origin = &e.url[..end];
            let s = sites.entry(&bare[..host]).or_insert(Site { weight: 0.0, origin, title: "" });
            s.weight += e.weight(now);
            if s.title.is_empty() && matches!(&e.url[end..], "" | "/") { s.title = &e.title; }
        }
        let mut all: Vec<_> = sites.into_iter().collect();
        all.sort_by(|a, b| b.1.weight.total_cmp(&a.1.weight).then(a.0.cmp(b.0)));
        all.truncate(n);
        all.into_iter().map(|(name, s)| (format!("{}/", s.origin), if s.title.is_empty() { name } else { s.title }.to_string())).collect()
    }

    pub fn len(&self) -> usize { self.list.len() }
    pub fn is_empty(&self) -> bool { self.list.is_empty() }
    /// Newest first.
    pub fn newest(&self) -> impl Iterator<Item = &Entry> { self.list.iter().rev() }

    #[cfg(test)]
    pub fn for_test(entries: Vec<Entry>) -> History { History { list: entries, lines: 0, file: "history.test".into(), ticking: (0, 0) } }
}

fn num(s: Option<&str>) -> Option<u64> { s?.parse().ok() }

/// A word to look for, whatever its case, without lowercasing what it is looked for in.
pub(crate) struct Needle { low: Vec<u8>, ascii: bool, rare: usize }

impl Needle {
    pub fn new(word: &str) -> Needle {
        let low = word.to_lowercase().into_bytes();
        // The byte least likely to be met in an address or a title.
        const COMMON: &[u8] = b"etaoinsrhl/.wpdcumg-fybvk0123456789=:&?_%";
        let rare = (0..low.len()).max_by_key(|&i| COMMON.iter().position(|c| *c == low[i]).unwrap_or(COMMON.len())).unwrap_or(0);
        Needle { ascii: low.is_ascii(), rare, low }
    }

    pub fn len(&self) -> usize { self.low.len() }
    pub fn as_str(&self) -> &str { std::str::from_utf8(&self.low).unwrap_or("") }

    /// 0 not there, 1 inside a word, 2 at the start of one.
    pub fn find(&self, text: &str) -> u8 {
        if self.low.is_empty() { return 2; }
        if self.ascii { return self.scan(text.as_bytes()); }
        if text.is_ascii() { 0 } else { self.scan(text.to_lowercase().as_bytes()) }
    }

    fn scan(&self, t: &[u8]) -> u8 {
        let n = self.low.len();
        if t.len() < n { return 0; }
        let (a, b) = (self.low[self.rare], self.low[self.rare].to_ascii_uppercase());
        let in_word = |c: u8| c >= 0x80 || c.is_ascii_alphanumeric();
        let hits = &t[self.rare..=t.len() - n + self.rare];
        let mut best = 0;
        for i in memchr::memchr2_iter(a, b, hits) {
            if t[i..i + n].eq_ignore_ascii_case(&self.low) {
                if i == 0 || !in_word(t[i - 1]) || !in_word(self.low[0]) { return 2; }
                best = 1;
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(v: Vec<&Entry>) -> Vec<String> { v.iter().map(|e| e.url.to_string()).collect() }

    #[test]
    fn remembers_and_reads_back() {
        store::test_init();
        let mut h = History::load_from("h1");
        assert!(h.is_empty());
        h.visit("https://a.com/", "A\tpage\n x", true, 10);
        h.visit("https://b.com/x#part", "", false, 20);
        h.visit("https://u:p@a.com/#top", "", false, 30);
        h.set_title("https://b.com/x", "Bé");
        h.set_title("https://nowhere.com/", "No");
        for no in ["about:blank", "search://settings", "https://search.invalid/history", "rusearch://app/history", "data:text/html,x", "https://a.com/\nx", "nonsense"] { h.visit(no, "x", true, 40); }
        h.visit("https://app.com/#/inbox", "In", false, 25);
        h.visit("file:///C:/x.html", "", false, 5);
        assert_eq!(h.len(), 4);
        assert_eq!(urls(h.search("", 9, 0)), ["https://a.com/", "https://app.com/#/inbox", "https://b.com/x", "file:///C:/x.html"]);
        let again = History::load_from("h1");
        assert_eq!(again.list, h.list);
        let a = again.search("A PAGE", 9, 0)[0];
        assert_eq!((&*a.title, a.visits, a.typed, a.last), ("A page x", 2, 1, 30));
        assert_eq!(urls(again.search("bÉ B.com", 9, 0)), ["https://b.com/x"]);
        assert!(again.search("a.com nope", 9, 0).is_empty());
        assert_eq!(urls(h.search("com", 1, 1)), ["https://app.com/#/inbox"]);
    }
    #[test]
    fn a_file_that_cannot_be_opened_is_never_written() {
        store::test_init();
        std::fs::create_dir_all(store::dir().join("h-held")).unwrap();
        let mut h = History::load_from("h-held");
        h.visit("https://a.com/", "A", false, 1);
        assert!(h.file.is_empty() && h.len() == 1);
        store::flush();
        assert!(store::dir().join("h-held").is_dir());
    }
    #[test]
    fn survives_a_damaged_file() {
        store::test_init();
        let mut data = b"v\t1\t0\thttps://a.com/\tA\nrubbish\nv\tx\t0\thttps://c.com/\t\n\xff\xfe\nt\thttps://zz.com/\tZ\nv\t2\t0\thttps://b.com/\tB\nv\t3\t0\thttps://torn.c".to_vec();
        store::write("h2", data.clone());
        let mut h = History::load_from("h2");
        assert_eq!(urls(h.search("", 9, 0)), ["https://b.com/", "https://a.com/"]);
        h.visit("https://d.com/", "", false, 4);
        assert_eq!(History::load_from("h2").len(), 3);
        // Cut at any byte.
        data.extend(b"om/\t\n");
        for end in 0..data.len() { store::write("h2", data[..end].to_vec()); assert!(History::load_from("h2").len() <= 3); store::flush(); }
    }
    #[test]
    fn forgetting_leaves_nothing_in_the_file() {
        store::test_init();
        let mut h = History::load_from("h3");
        for i in 0..10u64 { h.visit(&format!("https://secret{i}.com/"), "", false, i * 86400); }
        let text = || String::from_utf8(store::read("h3").unwrap_or_default()).unwrap();
        h.remove("https://secret3.com/");
        assert!(!text().contains("secret3") && text().contains("secret4"));
        h.clear(Some(8 * 86400));
        assert!(!text().contains("secret8") && !text().contains("secret9") && h.len() == 7);
        h.prune(0, 99 * 86400);
        assert_eq!(h.len(), 7);
        h.prune(2, 7 * 86400);
        assert_eq!(h.len(), 3);
        assert!(!text().contains("secret4"));
        h.visit("https://new.com/", "", false, 1);
        h.clear(None);
        assert!(h.is_empty() && text().is_empty());
        assert_eq!(History::load_from("h3").len(), 0);
    }
    #[test]
    fn the_file_stays_small() {
        store::test_init();
        let mut h = History::load_from("h4");
        for i in 0..9000 { h.visit("https://a.com/", "A", false, i); }
        assert!(store::read("h4").unwrap().len() < 100_000);
        for i in 0..5000 { h.set_title("https://a.com/", &format!("{i} s")); }
        let h = History::load_from("h4");
        assert_eq!(h.list[0].visits, 9000);
        assert!(h.lines < 4100);
    }
    #[test]
    fn a_clock_put_back_keeps_the_order() {
        store::test_init();
        let mut h = History::load_from("h5");
        for (u, t) in [("https://a.com/", 50), ("https://b.com/", 20), ("https://c.com/", 60), ("https://a.com/", 10)] { h.visit(u, "", false, t); }
        assert_eq!(urls(h.search("", 9, 0)), ["https://c.com/", "https://a.com/", "https://b.com/"]);
    }
    #[test]
    fn nothing_kept_when_turned_off() {
        store::test_init();
        settings::set(K::KEEP_HISTORY, &serde_json::json!(false)).unwrap();
        let mut h = History::load_from("h6");
        h.visit("https://a.com/", "", false, 1);
        assert!(h.is_empty());
    }
    #[test]
    fn top_sites() {
        store::test_init();
        let mut h = History::load_from("h7");
        for i in 0..5 { h.visit(&format!("https://www.a.com/{i}"), "deep", false, 100); }
        h.visit("https://b.com/", "Bee", false, 101);
        h.visit("https://b.com/", "", false, 102);
        h.visit("https://a.com/", "", false, 90);
        h.visit("http://c.com:81/x?y", "", false, 103);
        h.visit("file:///C:/x", "", false, 103);
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(h.top_sites(9), [s("https://www.a.com/", "a.com"), s("https://b.com/", "Bee"), s("http://c.com:81/", "c.com:81")]);
        assert_eq!(h.top_sites(1).len(), 1);
    }
    #[test]
    fn needles() {
        let f = |n: &str, t: &str| Needle::new(n).find(t);
        assert_eq!((f("api", "rapid API"), f("api", "rapid"), f("api", "ap"), f("", ""), f("É", "caf\u{e9}"), f("é", "cafe"), f("/x", "a/x")), (2, 1, 0, 2, 1, 0, 2));
        assert_eq!((f("aab", "aaab"), f("zz", "zZ"), f("a", "")), (1, 2, 0));
    }

    fn big() -> History {
        store::test_init();
        let list = (0..50_000u64).map(|i| Entry {
            url: format!("https://www.site{}.example.com/articles/2026/{:x}/some-longer-path-{i}?id={i}", i % 700, i * 7919).into(),
            title: format!("An Article About Something {i} | The Name Of Site {}", i % 700).into(), visits: 1 + (i % 5) as u32, typed: 0, last: 1_700_000_000 + i * 60,
        }).collect();
        History { list, lines: 0, file: "hbig".into(), ticking: (0, 0) }
    }
    #[test]
    #[ignore = "timing; run with --release"]
    fn speed() {
        let mut h = big();
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now(); h.rewrite(); store::flush(); println!("rewrite+flush {:.2} ms, {} KB", ms(t), store::read("hbig").unwrap().len() / 1024);
        let t = std::time::Instant::now(); let mut h = History::load_from("hbig"); println!("load {:.2} ms", ms(t));
        for q in ["something", "zebra", "article site 69999", "é", "example.com nothing"] {
            let t = std::time::Instant::now();
            for _ in 0..10 { std::hint::black_box(h.search(q, 100, 40_000)); }
            println!("search {q:?} {:.2} ms", ms(t) / 10.0);
        }
        let t = std::time::Instant::now(); for i in 0..100 { h.visit(&format!("https://new.com/{i}"), "x", false, 1_800_000_000); } println!("visit {:.3} ms", ms(t) / 100.0);
        let t = std::time::Instant::now(); h.top_sites(8); println!("top_sites {:.2} ms", ms(t));
        let bytes: usize = h.list.capacity() * size_of::<Entry>() + h.list.iter().map(|e| e.url.len() + e.title.len()).sum::<usize>();
        println!("memory {} KB for {}", bytes / 1024, h.len());
        let b = crate::bookmarks::Bookmarks::default();
        for q in ["a", "site", "site42", "article ab", "zebra", "exmaple thing"] {
            let t = std::time::Instant::now();
            for _ in 0..10 { std::hint::black_box(crate::omnibox::rows(q, &h, &b, &[], &[])); }
            print!("omnibox {q:?} {:.2} ms", ms(t) / 10.0);
            let t = std::time::Instant::now();
            for _ in 0..10 { std::hint::black_box(crate::omnibox::complete(q, &h, &b)); }
            println!(", of which completing {:.2} ms", ms(t) / 10.0);
        }
    }
}
