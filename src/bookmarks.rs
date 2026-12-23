//! Bookmarks: a flat list, each with the folder it sits in ("Work/Tools").

use crate::address;
use crate::{profiles, store};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt::Write;
use std::path::{Path, PathBuf};

/// Stands in for a slash inside a folder's own name, since ours split folders.
const SLASH: char = '\u{2215}';
const DEEPEST: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    /// "" for none, "A/B" for B inside A
    #[serde(skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// unix seconds
    pub added: u64,
}

#[derive(Default)]
pub struct Bookmarks {
    pub list: Vec<Bookmark>,
    /// "" for a list that was never read, which is never written either.
    file: String,
}

/// `https://a.com` and `https://a.com/` are one page.
fn same(url: &str) -> &str {
    let cut = url.strip_suffix('/').unwrap_or(url);
    if cut.find("://").is_some_and(|i| !cut[i + 3..].contains(['/', '?', '#'])) { cut } else { url }
}

fn folder(path: &str) -> String {
    path.split('/').map(str::trim).filter(|p| !p.is_empty()).take(DEEPEST).collect::<Vec<_>>().join("/")
}
fn within(parent: &str, name: &str) -> String {
    let name = name.trim().replace('/', &SLASH.to_string());
    folder(&format!("{parent}/{}", if name.is_empty() { "Folder" } else { &name }))
}

impl Bookmarks {
    /// The bookmarks of the first profile, which is "", or of another.
    pub fn load(profile: &str) -> Bookmarks {
        let mut b = Bookmarks { list: vec![], file: profiles::file("bookmarks", "json", profile).unwrap_or_default() };
        if !b.file.is_empty() { match read_or_keep(&b.file()) { Some(l) => b.list = l, None => b.file.clear() } }
        for m in &mut b.list { m.url = address::moved(&m.url) }
        b
    }
    #[cfg(not(test))]
    fn file(&self) -> &str { &self.file }
    /// A file of the running test's own.
    #[cfg(test)]
    fn file(&self) -> String { store::test_name(if self.file.is_empty() { "bookmarks.json" } else { &self.file }) }

    pub fn save(&self) {
        if self.file.is_empty() && !cfg!(test) { return; }
        if let Ok(b) = serde_json::to_vec(&self.list) { store::write(&self.file(), b); }
    }

    fn position(&self, url: &str) -> Option<usize> { let u = same(url); self.list.iter().position(|b| same(&b.url) == u) }
    pub fn has(&self, url: &str) -> bool { self.position(url).is_some() }

    /// Adds the page, or removes it if it is there. True when it is now a bookmark. Saves.
    pub fn toggle(&mut self, url: &str, title: &str, now: u64) -> bool {
        if self.remove(url) { return false; }
        self.add(url, title, "", now)
    }

    /// False if there is no address, or it is there already. Saves.
    pub fn add(&mut self, url: &str, title: &str, into: &str, now: u64) -> bool {
        let url = url.trim();
        if url.is_empty() || self.has(url) { return false; }
        self.list.push(Bookmark { url: url.into(), title: name(title, url), folder: folder(into), added: now });
        self.save();
        true
    }

    /// Saves.
    pub fn remove(&mut self, url: &str) -> bool {
        let Some(i) = self.position(url) else { return false };
        self.list.remove(i);
        self.save();
        true
    }

    /// Changes the bookmark at `old`. False if it isn't there, or the new
    /// address belongs to another. Saves.
    pub fn update(&mut self, old: &str, url: &str, title: &str, into: &str) -> bool {
        let url = url.trim();
        let Some(i) = self.position(old) else { return false };
        if url.is_empty() || self.position(url).is_some_and(|j| j != i) { return false; }
        let b = &mut self.list[i];
        (b.url, b.title, b.folder) = (url.into(), name(title, url), folder(into));
        self.save();
        true
    }

    /// Adds those with a web address that aren't here yet, and saves.
    fn take(&mut self, new: Vec<Bookmark>) -> usize {
        let mut seen: HashSet<String> = self.list.iter().map(|b| same(&b.url).to_string()).collect();
        let had = self.list.len();
        for mut b in new {
            b.url = b.url.trim().to_string();
            if address::host(&b.url).is_none() || !address::is_http(&b.url) || !seen.insert(same(&b.url).to_string()) { continue; }
            b.title = name(&b.title, &b.url);
            self.list.push(b);
        }
        let added = self.list.len() - had;
        if added > 0 { self.save(); }
        added
    }

    /// A bookmarks file as every browser exports one, read as loosely as they
    /// are written. Returns how many were new.
    pub fn import_html(&mut self, html: &str) -> usize {
        let mut out = vec![];
        // Each open list's folder, whole.
        let mut stack: Vec<String> = vec![];
        let mut heading: Option<(String, bool)> = None;
        let mut rest = html;
        while let Some(i) = rest.find('<') {
            rest = &rest[i + 1..];
            let (tag, after) = tag(rest);
            let word = tag.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("").to_ascii_lowercase();
            rest = after;
            match word.as_str() {
                "h3" | "a" => {
                    let end = title_end(rest);
                    let title = text_of(&rest[..end]);
                    rest = &rest[end..];
                    if word == "h3" { heading = Some((title, attribute(tag, "personal_toolbar_folder").is_some_and(|v| v.eq_ignore_ascii_case("true")))); }
                    else if let Some(url) = attribute(tag, "href") {
                        let added = attribute(tag, "add_date").and_then(|d| d.parse().ok()).unwrap_or(0);
                        out.push(Bookmark { url, title, folder: stack.last().cloned().unwrap_or_default(), added });
                    }
                }
                "dl" => {
                    let parent = stack.last().cloned().unwrap_or_default();
                    // The bookmarks bar's own pages belong at the top.
                    stack.push(match heading.take() { Some((n, false)) => within(&parent, &n), _ => parent });
                }
                "/dl" => { stack.pop(); }
                "!--" => if !tag.ends_with("--") { rest = rest.find("-->").map_or("", |i| &rest[i + 3..]) },
                _ => {}
            }
        }
        self.take(out)
    }

    /// Netscape's format, which every browser reads.
    pub fn export_html(&self) -> String {
        #[derive(Default)]
        struct Node<'a> { name: &'a str, folders: Vec<Node<'a>>, pages: Vec<&'a Bookmark> }
        fn put<'a>(n: &mut Node<'a>, path: &'a str, b: &'a Bookmark) {
            let (first, rest) = path.split_once('/').unwrap_or((path, ""));
            if first.is_empty() { n.pages.push(b); return; }
            let i = n.folders.iter().position(|f| f.name == first).unwrap_or_else(|| { n.folders.push(Node { name: first, ..Default::default() }); n.folders.len() - 1 });
            put(&mut n.folders[i], rest, b);
        }
        fn write(n: &Node, depth: usize, out: &mut String) {
            let pad = "    ".repeat(depth);
            for f in &n.folders {
                let _ = writeln!(out, "{pad}<DT><H3>{}</H3>\n{pad}<DL><p>", escape(&f.name.replace(SLASH, "/")));
                write(f, depth + 1, out);
                let _ = writeln!(out, "{pad}</DL><p>");
            }
            for b in &n.pages {
                let _ = writeln!(out, "{pad}<DT><A HREF=\"{}\" ADD_DATE=\"{}\">{}</A>", escape(&b.url), b.added, escape(&b.title));
            }
        }
        let paths: Vec<String> = self.list.iter().map(|b| folder(&b.folder)).collect();
        let mut root = Node::default();
        for (b, p) in self.list.iter().zip(&paths) { put(&mut root, p, b); }
        let mut out = String::from("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<!-- This is an automatically generated file.\n     It will be read and overwritten.\n     DO NOT EDIT! -->\n\
            <META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n    <DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Bookmarks bar</H3>\n    <DL><p>\n");
        write(&root, 2, &mut out);
        out.push_str("    </DL><p>\n</DL><p>\n");
        out
    }

    /// The `Bookmarks` file of a Chromium browser's profile.
    pub fn import_chromium(&mut self, json: &[u8]) -> usize {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Node { url: Option<String>, name: String, date_added: String, children: Vec<serde_json::Value> }
        fn walk(v: serde_json::Value, path: &str, depth: usize, out: &mut Vec<Bookmark>) {
            let Ok(n) = serde_json::from_value::<Node>(v) else { return };
            if let Some(url) = n.url {
                // Microseconds since 1601.
                let added = (n.date_added.parse::<u64>().unwrap_or(0) / 1_000_000).saturating_sub(11_644_473_600);
                out.push(Bookmark { url, title: n.name, folder: path.into(), added });
            } else {
                let path = if depth == 0 { path.to_string() } else { within(path, &n.name) };
                for c in n.children { walk(c, &path, depth + 1, out); }
            }
        }
        let Ok(mut file) = serde_json::from_slice::<serde_json::Value>(json) else { return 0 };
        let mut out = vec![];
        for (root, into) in [("bookmark_bar", ""), ("other", "Other bookmarks"), ("synced", "Mobile bookmarks"), ("workspaces_v2", "Workspaces")] {
            if let Some(v) = file.get_mut("roots").and_then(|r| r.get_mut(root)) { walk(v.take(), into, 0, &mut out); }
        }
        self.take(out)
    }
}

/// What the bookmark bar holds: the bookmarks in no folder, by their place in the list, then the outermost folders.
pub fn bar(list: &[Bookmark]) -> (Vec<usize>, Vec<String>) { inside(list, "") }

/// The bookmarks right in a folder, and the names of the folders right in it, each as first met.
pub fn inside(list: &[Bookmark], path: &str) -> (Vec<usize>, Vec<String>) {
    let (mut here, mut folders) = (vec![], vec![]);
    for (i, b) in list.iter().enumerate() {
        if b.folder == path { here.push(i); continue; }
        let rest = if path.is_empty() { Some(&*b.folder) } else { b.folder.strip_prefix(path).and_then(|r| r.strip_prefix('/')) };
        if let Some(name) = rest.and_then(|r| r.split('/').next()).filter(|n| !n.is_empty()) { if !folders.iter().any(|f| f == name) { folders.push(name.to_string()) } }
    }
    (here, folders)
}

/// How many of these widths go in the room there is. The button for the rest takes its share only when there is a rest.
pub fn fit(widths: &[f32], room: f32, more_w: f32) -> usize {
    if widths.iter().sum::<f32>() <= room { return widths.len(); }
    let mut used = 0.0;
    widths.iter().take_while(|w| { used += **w; used <= room - more_w }).count()
}

/// A list from one of our files. One that makes no sense is set aside, not written over.
/// None for one that is there and can't be opened: it is left alone, and so nothing is saved over it.
fn read_or_keep(file: &str) -> Option<Vec<Bookmark>> {
    let Some(data) = store::look(file).ok()? else { return Some(vec![]) };
    Some(serde_json::from_slice(&data).unwrap_or_else(|_| { store::write(&format!("{file}.damaged"), data); vec![] }))
}

fn name(title: &str, url: &str) -> String {
    let t = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() { address::pretty(url) } else { t }
}

/// A tag's inside and what follows it, minding quotes, which may hold a `>`.
fn tag(s: &str) -> (&str, &str) {
    let mut quote = 0;
    let b = s.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'"' | b'\'' if quote == 0 && i > 0 && b[i - 1] == b'=' => quote = c,
            c if c == quote => quote = 0,
            b'>' if quote == 0 => return (&s[..i], &s[i + 1..]),
            _ => {}
        }
    }
    // A quote never closed.
    s.find('>').map_or((s, ""), |i| (&s[..i], &s[i + 1..]))
}

/// Where a title stops: at its closing tag, or at the next item when that was left out.
fn title_end(text: &str) -> usize {
    let b = text.as_bytes();
    memchr::memchr_iter(b'<', b).find(|&i| ["</a", "</h3", "<dt", "<dl", "</dl"].iter().any(|t| b.get(i..i + t.len()).is_some_and(|x| x.eq_ignore_ascii_case(t.as_bytes())))).unwrap_or(b.len())
}

fn attribute(tag: &str, want: &str) -> Option<String> {
    let mut rest = tag.split_once(char::is_whitespace)?.1;
    loop {
        rest = rest.trim_start();
        let end = rest.find(|c: char| c == '=' || c.is_whitespace()).unwrap_or(rest.len());
        let (key, after) = rest.split_at(end);
        if rest.is_empty() { return None; }
        let Some(value) = after.trim_start().strip_prefix('=').map(str::trim_start) else { rest = after; if key.is_empty() { return None; } continue };
        let (v, next) = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split_once(q).unwrap_or((&value[1..], "")),
            _ => value.split_at(value.find(char::is_whitespace).unwrap_or(value.len())),
        };
        if key.eq_ignore_ascii_case(want) { return Some(unescape(v)); }
        rest = next;
    }
}

fn text_of(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(i) = rest.find('<') { out.push_str(&rest[..i]); rest = tag(&rest[i + 1..]).1; }
    out.push_str(rest);
    unescape(&out)
}

fn escape(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let known = rest.find(';').filter(|e| *e <= 10).and_then(|e| {
            let n = &rest[..e];
            let c = match n.to_ascii_lowercase().as_str() {
                "amp" => '&', "lt" => '<', "gt" => '>', "quot" => '"', "apos" => '\'', "nbsp" => ' ',
                l => match l.strip_prefix("#x") { Some(h) => u32::from_str_radix(h, 16).ok(), None => l.strip_prefix('#')?.parse().ok() }.and_then(char::from_u32)?,
            };
            Some((c, e))
        });
        match known { Some((c, e)) => { out.push(c); rest = &rest[e + 1..]; } None => out.push('&') }
    }
    out.push_str(rest);
    out
}

/// Every profile of the other Chromium browsers here that has bookmarks: its name and the file.
pub fn installed_browsers() -> Vec<(String, PathBuf)> {
    let folder = |v: &str| std::env::var_os(v).map(PathBuf::from).unwrap_or_default();
    browsers_in(&folder("LOCALAPPDATA"), &folder("APPDATA"))
}

fn browsers_in(local: &Path, roaming: &Path) -> Vec<(String, PathBuf)> {
    let mut found = vec![];
    let mut look = |browser: &str, dir: PathBuf| {
        let mut profiles: Vec<(String, PathBuf)> = vec![];
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.join("Bookmarks").is_file()).collect();
        dirs.sort();
        // Opera's one profile is the folder itself.
        if dir.join("Bookmarks").is_file() { dirs.insert(0, dir.clone()); }
        if dirs.is_empty() { return; }
        let state = std::fs::read(dir.join("Local State")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).unwrap_or_default();
        for d in dirs {
            let id = d.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let name = state["profile"]["info_cache"][&id]["name"].as_str().filter(|n| !n.is_empty()).map_or(id, str::to_string);
            profiles.push((name, d.join("Bookmarks")));
        }
        let many = profiles.len() > 1;
        found.extend(profiles.into_iter().map(|(n, p)| (if many { format!("{browser} ({n})") } else { browser.to_string() }, p)));
    };
    for (name, at) in [
        ("Chrome", "Google/Chrome"), ("Chrome Beta", "Google/Chrome Beta"), ("Chrome Dev", "Google/Chrome Dev"), ("Chrome Canary", "Google/Chrome SxS"),
        ("Edge", "Microsoft/Edge"), ("Edge Beta", "Microsoft/Edge Beta"), ("Edge Dev", "Microsoft/Edge Dev"), ("Edge Canary", "Microsoft/Edge SxS"),
        ("Brave", "BraveSoftware/Brave-Browser"), ("Vivaldi", "Vivaldi"), ("Chromium", "Chromium"), ("Arc", "Arc"),
    ] { look(name, local.join(at).join("User Data")); }
    for e in std::fs::read_dir(local.join("Packages")).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("TheBrowserCompany.Arc_") { look("Arc", e.path().join("LocalCache/Local/Arc/User Data")); }
    }
    for (name, at) in [("Opera", "Opera Stable"), ("Opera GX", "Opera GX Stable")] { look(name, roaming.join("Opera Software").join(at)); }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(b: &Bookmark) -> (&str, &str, &str, u64) { (&b.title, &b.url, &b.folder, b.added) }

    #[test]
    fn a_file_that_cannot_be_opened_is_left_alone() {
        store::test_init();
        // A folder in the file's place stands in for a file another program holds.
        let held = Bookmarks { list: vec![], file: "bookmarks.Held.json".into() }.file();
        std::fs::create_dir_all(store::dir().join(&held)).unwrap();
        assert_eq!(read_or_keep(&held), None);
        assert_eq!(read_or_keep(&(held + ".none")), Some(vec![]));
    }
    #[test]
    fn our_pages_kept_at_the_old_address_are_read_as_ours() {
        store::test_init();
        let mut a = Bookmarks::load("P7");
        a.list = vec![Bookmark { url: "https://search.invalid/history".into(), ..Default::default() }, Bookmark { url: "https://a.com/https://search.invalid/x".into(), ..Default::default() }];
        a.save();
        assert_eq!(Bookmarks::load("P7").list.iter().map(|b| &*b.url).collect::<Vec<_>>(), ["search://history", "https://a.com/https://search.invalid/x"]);
    }
    #[test]
    fn profiles_stay_apart() {
        store::test_init();
        let (mut a, mut b) = (Bookmarks::load(""), Bookmarks::load("P2"));
        assert!(a.add("https://a.com/", "", "", 1) && b.add("https://b.com/", "", "", 1));
        assert_eq!(Bookmarks::load("").list, a.list);
        assert_eq!(Bookmarks::load("P2").list, b.list);
        assert_ne!(a.list, b.list);
        assert!(Bookmarks::load("../P2").file.is_empty() && Bookmarks::load("../P2").list.is_empty());
    }

    #[test]
    fn changing_and_reading_back() {
        store::test_init();
        let mut b = Bookmarks::default();
        assert!(b.toggle("https://a.com/", " A \n x", 5));
        assert!(b.has("https://a.com") && !b.has("https://a.com/b"));
        assert!(b.add("https://b.com/x/", "", " Work / /Tools", 6));
        assert!(!b.add("https://b.com/x/", "again", "", 7) && !b.add(" ", "", "", 7));
        assert!(!b.has("https://b.com/x"));
        assert_eq!(row(&b.list[1]), ("b.com/x/", "https://b.com/x/", "Work/Tools", 6));
        assert!(!b.update("https://a.com/", "https://b.com/x/", "", ""));
        assert!(b.update("https://a.com/", "https://c.com/", "C", "Work"));
        assert_eq!(Bookmarks::load("").list, b.list);
        assert!(!b.toggle("https://c.com", "", 8));
        assert_eq!(Bookmarks::load("").list.len(), 1);
        store::write(&b.file(), b"{oops".to_vec());
        assert!(Bookmarks::load("").list.is_empty());
        assert_eq!(store::read(&(b.file() + ".damaged")).unwrap(), b"{oops");
    }
    #[test]
    fn html_there_and_back() {
        let made = [("https://a.com/?a=1&b=2", "A <b> & \"q\" 'é' &amp;", "", 1), ("https://b.com/", "B", "Work", 2), ("https://c.com/", "C", "Work/Deep∕er", 3), ("https://d.com/", "D", "Fun", 4)];
        let a = Bookmarks { list: made.iter().map(|m| Bookmark { url: m.0.into(), title: m.1.into(), folder: m.2.into(), added: m.3 }).collect(), ..Default::default() };
        let html = a.export_html();
        assert!(html.contains("<H3>Deep/er</H3>"));
        let mut b = Bookmarks::default();
        store::test_init();
        assert_eq!(b.import_html(&html), 4);
        assert_eq!(b.import_html(&html), 0);
        let sort = |b: &Bookmarks| { let mut l = b.list.clone(); l.sort_by_key(|b| b.added); l };
        assert_eq!(sort(&a), sort(&b));
        for i in 0..html.len() { if let Some(t) = html.get(..i) { Bookmarks::default().import_html(t); } }
    }
    #[test]
    fn loose_html() {
        store::test_init();
        let mut b = Bookmarks::default();
        let n = b.import_html("<!-- <a href=http://no.com>no</a> --><dl><DT><h3 id=1>One\n<dl><p><dt><a add_date=9 HREF='http://x.com/?a>b' icon=\"data:,=\">X <i>y</i> &#233;&#xE9;&bogus;</A><dt><a href=https://z.com/>Z</a>\
            <DT><A HREF=\"javascript:alert(1)\">J</A></dl><a href = \"https://top.com/\" >Top</a></dl></dl></dl><a href=\"https://after.com/\">After");
        assert_eq!(n, 4);
        assert_eq!(b.list.iter().map(row).collect::<Vec<_>>(), [("X y éé&bogus;", "http://x.com/?a>b", "One", 9), ("Z", "https://z.com/", "One", 0), ("Top", "https://top.com/", "", 0), ("After", "https://after.com/", "", 0)]);
        let deep = "<dl><h3>a</h3>".repeat(5000) + "<a href=https://deep.com/>d</a>";
        assert_eq!(b.import_html(&deep), 1);
        assert_eq!(b.list[4].folder.split('/').count(), DEEPEST);
        b.export_html();
        for bad in ["<", "<a", "<a href", "<a href=", "<a href=\"", "<!--", "&", "<h3>", "<é", "<a é=ñ>"] { b.import_html(bad); }
    }
    #[test]
    fn chromium_json() {
        store::test_init();
        let mut b = Bookmarks::default();
        let json = br#"{"checksum":"x","roots":{"bookmark_bar":{"children":[{"type":"url","name":"A","url":"https://a.com/","date_added":"13344473600000000"},
            {"type":"folder","name":"X/Y","children":[{"type":"url","name":"","url":"https://b.com/"},{"type":"url","name":"c","url":"chrome://x"},{"type":"url","name":"dup","url":"https://a.com"}]}],"type":"folder","name":"Bar"},
            "other":{"children":[{"type":"url","name":"O","url":"https://o.com/"}, 5]},"synced":null}}"#;
        assert_eq!(b.import_chromium(json), 3);
        assert_eq!(b.list.iter().map(row).collect::<Vec<_>>(), [("A", "https://a.com/", "", 1_700_000_000), ("b.com", "https://b.com/", "X∕Y", 0), ("O", "https://o.com/", "Other bookmarks", 0)]);
        for bad in [&b""[..], b"[]", b"{}", b"{\"roots\":5}", b"{\"roots\":{\"bookmark_bar\":7}}"] { assert_eq!(b.import_chromium(bad), 0); }
    }
    #[test]
    fn the_bar() {
        let list: Vec<Bookmark> = [("a", ""), ("b", "Work/Tools"), ("c", "Fun"), ("d", "Work"), ("e", ""), ("f", "Work/Tools/Deep"), ("g", "Worker")].iter().map(|(u, f)| Bookmark { url: u.to_string(), folder: f.to_string(), ..Default::default() }).collect();
        assert_eq!(bar(&list), (vec![0, 4], vec!["Work".to_string(), "Fun".into(), "Worker".into()]));
        assert_eq!(inside(&list, "Work"), (vec![3], vec!["Tools".to_string()]));
        assert_eq!(inside(&list, "Work/Tools"), (vec![1], vec!["Deep".to_string()]));
        assert_eq!(inside(&list, "Work/Tools/Deep"), (vec![5], vec![]));
        assert_eq!(inside(&list, "None"), (vec![], vec![]));
        assert_eq!(bar(&[]), (vec![], vec![]));
        assert_eq!(fit(&[10.0, 10.0, 10.0], 30.0, 8.0), 3);
        assert_eq!(fit(&[10.0, 10.0, 10.0], 29.0, 8.0), 2);
        assert_eq!(fit(&[10.0, 10.0, 10.0], 27.0, 8.0), 1);
        assert_eq!(fit(&[10.0], 5.0, 8.0), 0);
        assert_eq!(fit(&[10.0], -5.0, 8.0), 0);
        assert_eq!(fit(&[], 0.0, 8.0), 0);
    }
    #[test]
    fn finding_browsers() {
        let root = std::env::temp_dir().join(format!("rusearch-browsers-{}", std::process::id()));
        let file = |p: &str, t: &str| { let p = root.join(p); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap(); };
        file("l/Google/Chrome/User Data/Default/Bookmarks", "{}");
        file("l/Google/Chrome/User Data/Profile 1/Bookmarks", "{}");
        file("l/Google/Chrome/User Data/Local State", r#"{"profile":{"info_cache":{"Default":{"name":"Me"}}}}"#);
        file("l/Microsoft/Edge/User Data/Default/Bookmarks", "{}");
        file("l/Packages/TheBrowserCompany.Arc_x/LocalCache/Local/Arc/User Data/Default/Bookmarks", "{}");
        file("r/Opera Software/Opera Stable/Bookmarks", "{}");
        let names: Vec<String> = browsers_in(&root.join("l"), &root.join("r")).into_iter().map(|(n, p)| { assert!(p.is_file()); n }).collect();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(names, ["Chrome (Me)", "Chrome (Profile 1)", "Edge", "Arc", "Opera"]);
        installed_browsers();
    }
}
