//! What a profile is called on disk. Every such string comes from a file, so it is checked here before it names one.

/// Letters, digits, `_` and `-`, and not the folder Chromium keeps the first profile in.
pub fn valid(p: &str) -> bool {
    (1..=32).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') && !p.eq_ignore_ascii_case("default")
}
/// `bookmarks.json` for the first profile, which is "", and `bookmarks.P1.json` for P1. None for what can't be a profile.
pub fn file(base: &str, ext: &str, p: &str) -> Option<String> {
    if p.is_empty() { Some(format!("{base}.{ext}")) } else { valid(p).then(|| format!("{base}.{p}.{ext}")) }
}
/// A name Rusearch made up itself. Only such a folder of Chromium's is ever deleted.
pub fn ours(p: &str) -> bool {
    valid(p) && ["P", "Space"].iter().any(|s| p.strip_prefix(s).is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())))
}
/// The folder Chromium keeps a profile in, inside its own. Seen, not promised: it is `WV2Profile_` and the name in small letters.
pub fn folder(p: &str) -> String { if p.is_empty() { "Default".into() } else { format!("WV2Profile_{}", p.to_ascii_lowercase()) } }
/// Where a profile's bookmarks and history are. The first profile's are the files without a name, whatever Chromium calls it.
pub fn key(first: &str, p: &str) -> String { if first == p { String::new() } else { p.to_string() } }
/// Another profile that keeps its bookmarks and history in the same files as the one at `n`. `all` begins with the first.
pub fn sharer(all: &[&str], n: usize) -> Option<usize> {
    let first = all.first()?;
    (0..all.len()).find(|o| *o != n && same(&key(first, all[*o]), &key(first, all[n])))
}
/// A profile from before each had bookmarks and history of its own: it was shown the first one's, so it is given a copy,
/// once. The bookmarks file is written even when empty, and says it was done. False if the first profile's can't be read now.
pub fn inherit(p: &str) -> bool {
    use crate::store;
    if !ours(p) || !p.starts_with("Space") { return true; }
    let (Some(marks), Some(visits)) = (file("bookmarks", "json", p), file("history", "log", p)) else { return true };
    match (store::look(&marks), store::look(&visits)) { (Ok(None), Ok(None)) => {} _ => return true }
    let (Ok(m), Ok(v)) = (store::look("bookmarks.json"), store::look("history.log")) else { return false };
    if let Some(v) = v { store::write(&visits, v) }
    store::write(&marks, m.unwrap_or_else(|| b"[]".to_vec()));
    true
}
/// Profiles that left files or a folder here and that `known` doesn't hold, as their folder and file names tell.
pub fn strays(files: &[String], folders: &[String], known: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let named = files.iter().filter_map(|f| f.strip_prefix("bookmarks.").and_then(|r| r.strip_suffix(".json")).or_else(|| f.strip_prefix("history.").and_then(|r| r.strip_suffix(".log"))).map(str::to_string));
    // Chromium writes the name in small letters; ours begin with a capital.
    let kept = folders.iter().filter_map(|f| f.strip_prefix("WV2Profile_")).map(|n| match n.strip_prefix("space") { Some(d) => format!("Space{d}"), None => n.to_ascii_uppercase() });
    for p in named.chain(kept) { if ours(&p) && !known.iter().any(|k| same(k, &p)) && !out.iter().any(|k| same(k, &p)) { out.push(p) } }
    out
}
/// Windows takes P1 and p1 for one file, and so does Chromium.
pub fn same(a: &str, b: &str) -> bool { a.eq_ignore_ascii_case(b) }
pub fn fresh(now: u64, taken: impl Fn(&str) -> bool) -> String {
    (now..).map(|n| format!("P{n}")).find(|p| !taken(p)).unwrap_or_default()
}
/// A file in `avatars`: digits, a dot, and a kind of picture.
pub fn picture(name: &str) -> bool {
    name.split_once('.').is_some_and(|(n, e)| (1..=20).contains(&n.len()) && n.bytes().all(|c| c.is_ascii_digit()) && ["png", "jpg", "jpeg", "bmp", "gif"].contains(&e))
}
/// `#rrggbb` as 0xrrggbb.
pub fn colour(c: &str) -> Option<u32> {
    let hex = c.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|c| c.is_ascii_hexdigit()))?;
    u32::from_str_radix(hex, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(file("bookmarks", "json", "").unwrap(), "bookmarks.json");
        assert_eq!(file("history", "log", "P2").unwrap(), "history.P2.log");
        assert_ne!(file("bookmarks", "json", "P2"), file("bookmarks", "json", "P3"));
        for p in ["P2", "Space12", "a-b_c", &"x".repeat(32)] { assert!(valid(p), "{p}"); }
    }
    #[test]
    fn nothing_leaves_the_folder_or_lands_on_the_first_profile() {
        for p in ["..", "../x", "a/b", "a\\b", "C:", "C:\\x", "/x", "a.b", " ", "a b", "é", "Default", "DEFAULT", "x\0", &"x".repeat(33)] {
            assert!(!valid(p), "{p}");
            assert_eq!(file("bookmarks", "json", p), None, "{p}");
            assert!(!ours(p), "{p}");
        }
        assert!(!valid(""));
    }
    #[test]
    fn only_our_own_folders_go() {
        for p in ["P1", "P1766500000", "Space3"] { assert!(ours(p), "{p}"); }
        for p in ["", "P", "Space", "Crashpad", "P1a", "p1", "Work", "Default"] { assert!(!ours(p), "{p}"); }
    }
    #[test]
    fn fresh_ones_are_new() {
        assert_eq!(fresh(5, |_| false), "P5");
        assert_eq!(fresh(5, |p| same(p, "p5") || p == "P6"), "P7");
        assert!(ours(&fresh(1_766_500_000, |_| false)));
        assert_eq!((folder(""), folder("P5")), ("Default".into(), "WV2Profile_p5".into()));
    }
    #[test]
    fn the_first_profile_keeps_the_files_without_a_name() {
        assert_eq!((key("", ""), key("", "P2"), key("Space1", "Space1"), key("Space1", "")), ("".into(), "P2".into(), "".into(), "".into()));
        // An old first profile with sign-ins of its own, and one without: the same bookmarks, so neither is alone.
        assert_eq!(sharer(&["Space1", "", "P3"], 1), Some(0));
        assert_eq!(sharer(&["Space1", "", "P3"], 0), Some(1));
        assert_eq!(sharer(&["Space1", "", "P3"], 2), None);
        assert_eq!(sharer(&["", "P3", "p3"], 1), Some(2));
        assert_eq!(sharer(&["", "P3"], 1), None);
        assert_eq!(sharer(&[""], 0), None);
    }
    #[test]
    fn an_old_profile_gets_the_first_ones_once() {
        use crate::store;
        store::test_init();
        // No test names in here: these are the files' own names, which no other test writes.
        assert!(inherit("P77") && store::read("bookmarks.P77.json").is_none());
        store::write("bookmarks.json", b"[1]".to_vec());
        store::write("history.log", b"v".to_vec());
        assert!(inherit("Space77"));
        assert_eq!((store::read("bookmarks.Space77.json").unwrap(), store::read("history.Space77.log").unwrap()), (b"[1]".to_vec(), b"v".to_vec()));
        store::write("bookmarks.json", b"[2]".to_vec());
        store::remove("history.Space77.log");
        assert!(inherit("Space77") && inherit("P77") && inherit("../x"));
        assert_eq!(store::read("bookmarks.Space77.json").unwrap(), b"[1]");
        assert!(store::read("history.Space77.log").is_none() && store::read("bookmarks.P77.json").is_none());
        store::remove("bookmarks.json");
        store::remove("history.log");
        assert!(inherit("Space78"));
        assert_eq!(store::read("bookmarks.Space78.json").unwrap(), b"[]");
    }
    #[test]
    fn what_no_profile_claims_is_found() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let files = s(&["bookmarks.json", "bookmarks.P2.json", "history.P2.log", "history.Space3.log", "bookmarks.Work.json", "bookmarks.P9.json.damaged", "history.log", "bookmarks...json"]);
        let folders = s(&["Default", "WV2Profile_p2", "WV2Profile_p5", "WV2Profile_space4", "WV2Profile_work", "Crashpad"]);
        assert_eq!(strays(&files, &folders, &["", "p5"]), ["P2", "Space3", "Space4"]);
        assert!(strays(&files, &folders, &["P2", "Space3", "P5", "Space4"]).is_empty());
    }
    #[test]
    fn pictures_and_colours() {
        for n in ["1.png", "1766500000.jpeg", "2.gif"] { assert!(picture(n), "{n}"); }
        for n in ["", "a.png", "1.exe", "1.PNG", "../1.png", "1.png.exe", "1", ".png", "1/2.png", "C:1.png"] { assert!(!picture(n), "{n}"); }
        assert_eq!(colour("#ff8000"), Some(0xff8000));
        for c in ["", "ff8000", "#ff800", "#ff80000", "#gg0000", "#+f8000"] { assert_eq!(colour(c), None, "{c}"); }
    }
}
