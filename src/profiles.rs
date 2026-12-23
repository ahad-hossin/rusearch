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
    fn pictures_and_colours() {
        for n in ["1.png", "1766500000.jpeg", "2.gif"] { assert!(picture(n), "{n}"); }
        for n in ["", "a.png", "1.exe", "1.PNG", "../1.png", "1.png.exe", "1", ".png", "1/2.png", "C:1.png"] { assert!(!picture(n), "{n}"); }
        assert_eq!(colour("#ff8000"), Some(0xff8000));
        for c in ["", "ff8000", "#ff800", "#ff80000", "#gg0000", "#+f8000"] { assert_eq!(colour(c), None, "{c}"); }
    }
}
