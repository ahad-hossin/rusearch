//! Commands and the keys that run them. Every key can be changed or removed.

use serde_json::{json, Map, Value};
use std::cell::RefCell;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Combo { pub vk: u16, pub ctrl: bool, pub shift: bool, pub alt: bool }

const NAMED: &[(&str, u16)] = &[
    ("Tab", 0x09), ("Enter", 0x0D), ("Escape", 0x1B), ("Space", 0x20), ("PageUp", 0x21), ("PageDown", 0x22), ("End", 0x23), ("Home", 0x24),
    ("Left", 0x25), ("Up", 0x26), ("Right", 0x27), ("Down", 0x28), ("Insert", 0x2D), ("Delete", 0x2E), ("Backspace", 0x08),
    (";", 0xBA), ("=", 0xBB), (",", 0xBC), ("-", 0xBD), (".", 0xBE), ("/", 0xBF), ("`", 0xC0), ("[", 0xDB), ("\\", 0xDC), ("]", 0xDD), ("'", 0xDE),
    ("Plus", 0x6B), ("Minus", 0x6D),
];

impl Combo {
    pub fn parse(text: &str) -> Option<Combo> {
        let mut c = Combo { vk: 0, ctrl: false, shift: false, alt: false };
        for part in text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" => c.ctrl = true,
                "shift" => c.shift = true,
                "alt" => c.alt = true,
                p => {
                    if c.vk != 0 { return None; }
                    c.vk = if let Some((_, vk)) = NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(p)) { *vk }
                    else if p.len() == 1 && p.as_bytes()[0].is_ascii_alphanumeric() { p.to_ascii_uppercase().as_bytes()[0] as u16 }
                    else { p.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=24).contains(n))? + 0x6F };
                }
            }
        }
        (c.vk != 0).then_some(c)
    }
    /// A plain letter would stop you typing it.
    pub fn usable(&self) -> bool { self.ctrl || self.alt || (0x70..=0x87).contains(&self.vk) }
}

impl std::fmt::Display for Combo {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if self.ctrl { f.write_str("Ctrl+")? }
        if self.alt { f.write_str("Alt+")? }
        if self.shift { f.write_str("Shift+")? }
        if let Some((n, _)) = NAMED.iter().find(|(_, vk)| *vk == self.vk) { f.write_str(n) }
        else if (0x70..=0x87).contains(&self.vk) { write!(f, "F{}", self.vk - 0x6F) }
        else { write!(f, "{}", self.vk as u8 as char) }
    }
}

macro_rules! commands {
    ($( $section:literal { $( $id:ident $name:literal $title:literal $($key:literal)?; )* } )*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Cmd { $($( $id, )*)* }
        /// command, id, title, section, default key
        pub static COMMANDS: &[(Cmd, &str, &str, &str, &str)] = &[ $($( (Cmd::$id, $name, $title, $section, concat!($($key)?)), )*)* ];
    };
}

commands! {
"File" {
    NewTab "file.newTab" "New tab" "Ctrl+T";
    NewPrivate "file.newPrivate" "New private tab" "Ctrl+Shift+N";
    NewWindow "file.newWindow" "New window" "Ctrl+N";
    OpenAddress "file.address" "Open address" "Ctrl+L";
    OpenFile "file.open" "Open file" "Ctrl+O";
    CloseTab "file.closeTab" "Close tab" "Ctrl+W";
    CloseWindow "file.closeWindow" "Close window" "Ctrl+Shift+W";
    Reopen "file.reopen" "Reopen closed tab" "Ctrl+Shift+T";
    Print "file.print" "Print" "Ctrl+P";
    SavePage "file.save" "Save page as" "Ctrl+S";
    SavePdf "file.pdf" "Save as PDF";
    Quit "file.quit" "Quit" "Ctrl+Shift+Q";
}
"View" {
    Reload "view.reload" "Reload page" "Ctrl+R";
    Reload2 "view.reloadF5" "Reload page, second key" "F5";
    ReloadHard "view.reloadHard" "Reload without the cache" "Ctrl+Shift+R";
    Stop "view.stop" "Stop loading";
    ToggleColumn "view.column" "Hide or show the tabs" "Ctrl+Shift+S";
    ToggleTop "view.top" "Tabs across the top or down the side";
    ToggleBar "view.toolbar" "Show or hide the toolbar";
    ToggleMarks "view.bookmarkBar" "Show or hide the bookmark bar" "Ctrl+Shift+B";
    FullScreen "view.fullScreen" "Full screen" "F11";
    Reader "view.reader" "Reading mode" "Alt+R";
    Float "view.float" "Float the video" "Alt+P";
    Darken "view.darken" "Darken this site" "Alt+D";
    Hide "view.hide" "Hide something on this page" "Ctrl+Shift+H";
    Unhide "view.unhide" "Show everything hidden on this site";
    ZoomIn "view.zoomIn" "Zoom in" "Ctrl+=";
    ZoomOut "view.zoomOut" "Zoom out" "Ctrl+-";
    ZoomReset "view.zoomReset" "Actual size" "Ctrl+0";
    DevTools "view.devtools" "Developer tools" "F12";
    TaskManager "view.tasks" "Chromium's task manager" "Shift+F12";
    OnTop "view.onTop" "Keep windows on top";
}
"Tabs" {
    Back "tabs.back" "Back" "Alt+Left";
    Forward "tabs.forward" "Forward" "Alt+Right";
    Home "tabs.home" "Home page" "Alt+Home";
    NextTab "tabs.next" "Next tab" "Ctrl+PageDown";
    PrevTab "tabs.previous" "Previous tab" "Ctrl+PageUp";
    Recent "tabs.recent" "Last tab used" "Ctrl+Tab";
    RecentBack "tabs.recentBack" "Last tab used, backwards" "Ctrl+Shift+Tab";
    SearchTabs "tabs.search" "Search tabs and commands" "Ctrl+K";
    Pin "tabs.pin" "Pin or unpin tab" "Alt+Z";
    Rename "tabs.rename" "Rename tab";
    Duplicate "tabs.duplicate" "Duplicate tab" "Alt+Shift+D";
    CopyAddress "tabs.copy" "Copy address" "Ctrl+Shift+C";
    CopyMarkdown "tabs.copyMarkdown" "Copy as Markdown link";
    PasteGo "tabs.pasteGo" "Paste and go" "Ctrl+Shift+V";
    Mute "tabs.mute" "Mute or unmute tab" "Alt+M";
    Sleep "tabs.sleep" "Put tab to sleep";
    SleepOthers "tabs.sleepOthers" "Put all other tabs to sleep";
    KeepAwake "tabs.awake" "Keep this site awake, or stop";
    CloseOthers "tabs.closeOthers" "Close other tabs";
    CloseAfter "tabs.closeAfter" "Close tabs after this one";
    MoveUp "tabs.moveUp" "Move tab back" "Ctrl+Shift+PageUp";
    MoveDown "tabs.moveDown" "Move tab forward" "Ctrl+Shift+PageDown";
    ToWindow "tabs.toWindow" "Move tab to a new window";
}
"Previews" {
    PreviewOpen "preview.open" "Keep the preview as a tab" "Ctrl+Shift+Enter";
    PreviewSplit "preview.split" "Put the preview beside the page";
    PreviewClose "preview.close" "Close the preview";
}
"Split view" {
    Split "split.add" "Add a page beside this one" "Alt+N";
    Unsplit "split.separate" "Separate split pages";
    FocusLeft "split.left" "Go to the page on the left" "Ctrl+Alt+Left";
    FocusRight "split.right" "Go to the page on the right" "Ctrl+Alt+Right";
}
"Profiles" {
    NewSpace "spaces.new" "New profile";
    NextSpace "spaces.next" "Next profile" "Ctrl+Alt+Down";
    PrevSpace "spaces.previous" "Previous profile" "Ctrl+Alt+Up";
    RenameSpace "spaces.rename" "Rename profile";
    DeleteSpace "spaces.delete" "Remove profile";
}
"Find" {
    Find "find.open" "Find on page" "Ctrl+F";
    FindNext "find.next" "Find next" "F3";
    FindPrev "find.previous" "Find previous" "Shift+F3";
}
"Yours" {
    Bookmark "yours.bookmark" "Bookmark this page, or remove it" "Ctrl+D";
    Bookmarks "yours.bookmarks" "Bookmarks" "Ctrl+Shift+O";
    History "yours.history" "History" "Ctrl+H";
    Downloads "yours.downloads" "Downloads" "Ctrl+J";
    Extensions "yours.extensions" "Extensions";
    Extension "yours.extension" "Open the first extension";
    Sites "yours.sites" "Changes to sites";
    ShieldSite "yours.shield" "Pause or resume blocking on this site";
    ClearData "yours.clear" "Clear browsing data" "Ctrl+Shift+Delete";
    Settings "yours.settings" "Settings" "Ctrl+,";
}
}

thread_local! {
    /// Parallel to COMMANDS.
    static KEYS: RefCell<Vec<Option<Combo>>> = RefCell::new(defaults());
}
fn defaults() -> Vec<Option<Combo>> { COMMANDS.iter().map(|c| Combo::parse(c.4)).collect() }

pub fn command_for(c: Combo) -> Option<Cmd> {
    KEYS.with_borrow(|k| k.iter().position(|x| *x == Some(c)).map(|i| COMMANDS[i].0))
}
pub fn key_of(cmd: Cmd) -> Option<Combo> { KEYS.with_borrow(|k| k[cmd as usize]) }
pub fn by_id(id: &str) -> Option<Cmd> { COMMANDS.iter().find(|c| c.1 == id).map(|c| c.0) }
pub fn title(cmd: Cmd) -> &'static str { COMMANDS[cmd as usize].2 }

/// Gives a command a key, or none for "". A key already in use is refused by name.
pub fn assign(id: &str, text: &str) -> Result<(), String> {
    let cmd = by_id(id).ok_or("No such command")?;
    let combo = if text.trim().is_empty() { None } else {
        let c = Combo::parse(text).ok_or_else(|| format!("{text} isn't a key Rusearch knows"))?;
        if !c.usable() { return Err("Add Ctrl or Alt, or use a function key".into()); }
        if let Some(other) = command_for(c).filter(|o| *o != cmd) { return Err(format!("{c} already runs “{}”", title(other))); }
        Some(c)
    };
    KEYS.with_borrow_mut(|k| k[cmd as usize] = combo);
    Ok(())
}
pub fn reset_all() { KEYS.set(defaults()) }

/// Loads overrides, all at once so two keys can swap places.
pub fn load(map: &Map<String, Value>) {
    let mut keys = defaults();
    for (id, v) in map {
        if let (Some(cmd), Some(text)) = (by_id(id), v.as_str()) {
            keys[cmd as usize] = Combo::parse(text).filter(Combo::usable);
        }
    }
    KEYS.set(keys);
}
pub fn dump() -> Map<String, Value> {
    KEYS.with_borrow(|k| COMMANDS.iter().zip(k).zip(defaults()).filter(|((_, k), d)| **k != *d)
        .map(|((c, k), _)| (c.1.to_string(), json!(k.map(|k| k.to_string()).unwrap_or_default()))).collect())
}
pub fn schema() -> Value {
    KEYS.with_borrow(|k| COMMANDS.iter().zip(k).map(|(c, k)| json!({"id": c.1, "title": c.2, "section": c.3,
        "default": c.4, "key": k.map(|k| k.to_string()).unwrap_or_default()})).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_parse_and_never_clash() {
        let mut seen = std::collections::HashMap::new();
        for (i, c) in COMMANDS.iter().enumerate() {
            assert_eq!(c.0 as usize, i);
            if c.4.is_empty() { continue }
            let k = Combo::parse(c.4).unwrap_or_else(|| panic!("{}", c.4));
            assert!(k.usable() || c.4.starts_with("Shift+F"), "{}", c.4);
            assert_eq!(Combo::parse(&k.to_string()), Some(k));
            if let Some(o) = seen.insert(k, c.1) { panic!("{} and {o} share {k}", c.1) }
        }
    }
    #[test]
    fn assigning() {
        assert!(assign("file.newTab", "Ctrl+W").unwrap_err().contains("Close tab"));
        assert!(assign("file.newTab", "T").is_err());
        assert!(assign("file.newTab", "Ctrl+Nope").is_err());
        assign("file.newTab", "").unwrap();
        assert_eq!(dump()["file.newTab"], "");
        assign("file.closeTab", "Ctrl+T").unwrap();
        load(&dump());
        assert_eq!(command_for(Combo::parse("ctrl+t").unwrap()), Some(Cmd::CloseTab));
    }
}
