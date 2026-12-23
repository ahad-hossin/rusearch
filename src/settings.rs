//! Every setting, written down once.
//!
//! One table drives storage, validation, the Settings page and its search, so
//! a setting can't exist without being editable. `settings.json` holds only
//! what differs from the defaults.

use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub enum Kind {
    Bool(bool),
    /// default, min, max, step, unit
    Int(i64, i64, i64, i64, &'static str),
    /// default, placeholder
    Text(&'static str, &'static str),
    /// default, (value, label)
    Choice(&'static str, &'static [(&'static str, &'static str)]),
    /// default `#rrggbb`; empty means "automatic" and is allowed
    Color(&'static str),
    Folder(&'static str),
    File(&'static str),
    /// default lines, placeholder
    List(&'static [&'static str], &'static str),
}

pub struct Def {
    pub key: &'static str,
    pub page: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    pub kind: Kind,
    /// Chromium reads this at start only.
    pub restart: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    B(bool),
    I(i64),
    S(Arc<str>),
    L(Arc<[String]>),
}

macro_rules! settings {
    ($( $page:literal / $group:literal { $( $(#[$r:ident])? $id:ident $key:literal $title:literal, $detail:literal, $kind:expr; )* } )*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[repr(u16)]
        pub enum K { $($( $id, )*)* }
        pub static DEFS: &[Def] = &[ $($( Def {
            key: $key, page: $page, group: $group, title: $title, detail: $detail, kind: $kind,
            restart: settings!(@r $($r)?),
        }, )*)* ];
        pub static KEYS: &[K] = &[ $($( K::$id, )*)* ];
    };
    (@r restart) => { true };
    (@r) => { false };
}

use Kind::*;

const PERM: &[(&str, &str)] = &[("ask", "Ask"), ("allow", "Allow"), ("block", "Block")];
pub const ENGINES: &[(&str, &str)] = &[
    ("google", "Google"), ("duckduckgo", "DuckDuckGo"), ("bing", "Bing"), ("ecosia", "Ecosia"),
    ("startpage", "Startpage"), ("kagi", "Kagi"), ("brave", "Brave Search"), ("qwant", "Qwant"), ("custom", "Custom"),
];

settings! {
"General" / "Starting" {
    STARTUP "start.with" "When Rusearch opens", "What you find in the window", Choice("continue", &[("continue", "Tabs from last time"), ("newtab", "A new tab"), ("home", "The home page")]);
    HOMEPAGE "start.home" "Home page", "The address opened by the Home command, and at start if chosen above", Text("", "https://example.com");
    CONFIRM_QUIT "start.confirmQuit" "Confirm before quitting", "Ask before closing the last window with more than one tab", Bool(false);
    GLOBAL_HOTKEY "start.hotkey" "Open from any app", "A key that brings Rusearch forward on a new tab, such as Ctrl+Alt+Space. Empty for none", Text("", "Ctrl+Alt+Space");
    ON_TOP "window.onTop" "Keep windows on top", "Rusearch stays above other apps", Bool(false);
}
"General" / "Downloads" {
    DL_FOLDER "downloads.folder" "Save to", "Empty for your Downloads folder", Folder("");
    DL_ASK "downloads.ask" "Ask where to save each file", "A save window for every download", Bool(false);
    DL_PAGE "downloads.show" "Open Downloads when a file comes in", "The list opens in a tab of its own", Bool(false);
    DL_BUBBLE "downloads.bubble" "Use Chromium's download bubble", "The small list over the page, as in Edge", Bool(true);
    DL_KEEP "downloads.keep" "Downloads to remember", "How many finished downloads stay in the list. The files are never touched", Int(100, 0, 1000, 10, "");
}
"Appearance" / "Light and dark" {
    THEME "look.theme" "Appearance", "Light, dark, or whatever Windows is doing. Pages follow it too", Choice("system", &[("system", "Same as Windows"), ("light", "Light"), ("dark", "Dark")]);
    DARKEN "look.darken" "Darken pages that stay light", "Chromium's own dark mode, for pages with none", Bool(false);
}
"Appearance" / "Tabs and frame" {
    TABS_AT "look.tabs" "Tabs", "Down a side, or across the top", Choice("left", &[("left", "Down the left"), ("right", "Down the right"), ("top", "Across the top")]);
    TOOLBAR "look.toolbar" "Toolbar above the page", "Back, forward, reload and the address, with the tabs down a side", Bool(true);
    AUTOHIDE "look.autohide" "Hide the column until the pointer reaches the edge", "The page takes the whole window", Bool(false);
    COMPACT "look.icons" "Icons only", "The column narrows to one icon per tab", Bool(false);
    CARD "look.card" "The page as a card", "Rounded, with a little room around it", Bool(true);
    CARD_GAP "look.cardGap" "Room around the card", "", Int(6, 0, 32, 1, "px");
    CARD_R "look.cardRadius" "Corners of the card", "", Int(9, 0, 28, 1, "px");
    ADDRESS_SHOWS "look.address" "The address shows", "In the toolbar, at rest", Choice("site", &[("site", "The site only"), ("full", "The whole address"), ("title", "The page's title")]);
    ADDRESS_MID "look.addressCentre" "Address in the middle", "A narrower field, centred in the toolbar", Bool(false);
    MARKS "look.bookmarkBar" "Bookmark bar", "A row of your bookmarks under the toolbar. Hidden while there are none", Bool(true);
    GLYPH "look.glyph" "Tabs show", "The site's icon, a letter, or neither", Choice("icon", &[("icon", "The site's icon"), ("letter", "A letter"), ("none", "Only the title")]);
    CLOSE_BTN "look.close" "Close button on tabs", "", Choice("hover", &[("hover", "Under the pointer"), ("always", "Always"), ("never", "Never")]);
    DIM "look.dim" "Dim sleeping tabs", "A resting tab fades until you go to it", Bool(true);
    LOADLINE "look.loading" "Loading line", "A thin line along the page's top while it loads", Bool(true);
    FOOT "look.foot" "Buttons beside the tabs", "Settings and downloads", Bool(true);
    NEWTAB_BTN "look.newTabButton" "New tab row", "Under the last tab", Bool(true);
}
"Appearance" / "Movement" {
    MOTION "look.motion" "Animations", "Tabs glide, the highlight slides, previews grow out of their link", Choice("system", &[("system", "Same as Windows"), ("on", "On"), ("off", "Off")]);
    MOTION_SPEED "look.speed" "Speed", "Higher is quicker", Int(100, 25, 400, 25, "%");
}
"Appearance" / "Sizes" {
    SIDE_W "size.column" "Column width", "Or drag its edge", Int(208, 140, 520, 4, "px");
    ROW_H "size.row" "Tab height", "", Int(29, 22, 60, 1, "px");
    BAR_H "size.toolbar" "Toolbar height", "", Int(36, 32, 64, 1, "px");
    TOPTAB_W "size.topTab" "Widest tab across the top", "", Int(190, 80, 400, 4, "px");
    PIN_H "size.pin" "Pinned square size", "", Int(34, 26, 80, 1, "px");
    RADIUS "size.radius" "Corner roundness", "Tabs, pins and fields", Int(7, 0, 24, 1, "px");
    FONT "size.font" "Font", "Any font installed on this PC", Text("Segoe UI Variable Text", "Segoe UI");
    FONT_SZ "size.text" "Text size", "In tabs and panels", Int(13, 9, 24, 1, "px");
    CORNERS "window.corners" "Window corners", "Windows 11", Choice("round", &[("round", "Round"), ("small", "Slightly round"), ("square", "Square")]);
}
"Appearance" / "Colours" {
    C_FRAME_L "color.frame.light" "Frame, light", "Behind the tabs", Color("#f0f0f1");
    C_GROUND_L "color.ground.light" "Blank page, light", "", Color("#ffffff");
    C_INK_L "color.ink.light" "Text, light", "", Color("#171717");
    C_MUTED_L "color.muted.light" "Quiet text, light", "", Color("#707075");
    C_WASH_L "color.wash.light" "Selected tab, light", "", Color("#ffffff");
    C_FRAME_D "color.frame.dark" "Frame, dark", "", Color("#161617");
    C_GROUND_D "color.ground.dark" "Blank page, dark", "", Color("#1e1e20");
    C_INK_D "color.ink.dark" "Text, dark", "", Color("#ededed");
    C_MUTED_D "color.muted.dark" "Quiet text, dark", "", Color("#98989d");
    C_WASH_D "color.wash.dark" "Selected tab, dark", "", Color("#2c2c2f");
    C_ACCENT "color.accent" "Accent", "The loading line, focus and private tabs", Color("#2f6fed");
}
"New tab" / "Background" {
    HOME_BG "home.background" "Behind a blank tab", "Drawn by Rusearch itself: a blank tab runs no page and costs no memory", Choice("none", &[("none", "Nothing"), ("color", "A colour"), ("gradient", "A gradient"), ("image", "A picture")]);
    HOME_C1 "home.color1" "Colour", "", Color("#dfe7f5");
    HOME_C2 "home.color2" "Second colour", "For a gradient", Color("#f5dfe7");
    HOME_ANGLE "home.angle" "Gradient angle", "", Int(135, 0, 360, 5, "°");
    HOME_IMAGE "home.image" "Picture", "Fills the tab, cropped to fit", File("");
}
"New tab" / "On the page" {
    HOME_SITES "home.sites" "Your sites", "The ones you visit most, one click away", Bool(true);
    HOME_COUNT "home.count" "How many sites", "", Int(8, 1, 24, 1, "");
    HOME_TEXT "home.text" "A line of text", "Shown above the address field. Empty for none", Text("", "Good morning");
}
"Tabs" / "New tabs" {
    NEW_AT "tabs.newAt" "New tab position", "Where Ctrl+T's tab goes", Choice("end", &[("end", "At the end"), ("after", "After the tab you're on")]);
    LINK_AT "tabs.linkAt" "Links that open a tab", "Where they go", Choice("after", &[("after", "After their page"), ("end", "At the end")]);
    LINK_FRONT "tabs.linkFront" "Go to a tab a link opens", "Off, it opens behind", Bool(true);
    NEW_PRIVATE "tabs.private" "New tabs are private", "Nothing is kept once they close", Bool(false);
    LAZY_LINKS "tabs.lazy" "Load background tabs when you go to them", "A tab opened behind waits, and uses no memory until then", Bool(false);
    POPUPS_BLOCK "tabs.blockPopups" "Block pop-ups", "Windows a page opens without a click", Bool(true);
    POPUPS_SMALL "tabs.smallPopups" "Open sized pop-ups in small windows", "Off, they become tabs", Bool(true);
}
"Tabs" / "Previews" {
    PREVIEW "preview.click" "Preview a link with", "The page opens over the one you're on, to look at, keep or put away", Choice("alt", &[("alt", "Alt and a click"), ("shift", "Shift and a click"), ("site", "A plain click, for links to other sites"), ("all", "A plain click, for every link"), ("off", "The right-click menu only")]);
    PREVIEW_PINS "preview.pins" "From pinned tabs, a plain click", "Links to other sites open as a preview, so a pinned tab stays where it is", Bool(true);
    PREVIEW_W "preview.width" "Preview width", "Of the page behind it", Int(82, 40, 100, 1, "%");
    PREVIEW_H "preview.height" "Preview height", "", Int(94, 40, 100, 1, "%");
    PREVIEW_DIM "preview.dim" "Darken the page behind", "", Int(32, 0, 90, 2, "%");
}
"Tabs" / "Closing and switching" {
    CLOSE_TO "tabs.closeTo" "Closing a tab goes to", "", Choice("previous", &[("previous", "The one you were on before"), ("next", "The one beside it")]);
    LAST_CLOSE "tabs.last" "Closing the last tab", "", Choice("blank", &[("blank", "Leaves a new tab"), ("window", "Closes the window")]);
    MRU "tabs.recent" "Ctrl+Tab goes to the last tab used", "Off, to the next in the row", Bool(true);
    MIDDLE_CLOSE "tabs.middleClose" "Middle click closes a tab", "", Bool(true);
    DBL_CLICK "tabs.doubleClick" "Double click on a tab", "", Choice("rename", &[("rename", "Renames it"), ("pin", "Pins it"), ("close", "Closes it"), ("reload", "Reloads it"), ("none", "Nothing")]);
    WHEEL_SWITCH "tabs.wheel" "The wheel over the tabs switches tab", "Off, it scrolls the list", Bool(false);
    UNDO_KEEP "tabs.undo" "Closed tabs to remember", "For Reopen Closed Tab", Int(25, 0, 200, 5, "");
    AUTOCLOSE "tabs.autoClose" "Close tabs left alone for", "Pinned tabs stay. 0 for never", Int(0, 0, 90, 1, "days");
}
"Memory" / "Tabs you aren't using" {
    SLEEP "memory.sleep" "Rest tabs you aren't using", "They stay loaded and are there at once when you go back. Turn off to leave them running", Bool(true);
    FREEZE_MIN "memory.freeze" "Pause a hidden tab after", "It stops running and stays in memory just as it was. Tabs playing sound, downloading or allowed to notify you aren't paused. 0 for never", Int(2, 0, 1440, 1, "min");
    UNLOAD "memory.when" "Unload tabs", "An unloaded tab loads again when you go back to it", Choice("short", &[("short", "Only when the PC runs out of memory"), ("early", "When memory is getting tight"), ("never", "Never")]);
    EXPECT "memory.expect" "Get a tab ready as you point at it", "Wakes a paused tab, and loads an unloaded one, a moment before you click", Bool(true);
    SLEEP_MIN "memory.unload" "Also unload after", "Whatever memory there is. 0 for never", Int(0, 0, 10080, 5, "min");
    MAX_LIVE "memory.live" "Pages kept loaded at most", "0 for no limit", Int(0, 0, 200, 1, "");
    SLEEP_PINS "memory.pins" "Pinned tabs may be unloaded", "After all the others", Bool(true);
    SLEEP_FORMS "memory.forms" "Keep tabs with something typed", "A page holding unsent text is never unloaded on its own", Bool(true);
    AWAKE "memory.awake" "Sites that never sleep", "One a line", List(&[], "music.youtube.com");
}
"Memory" / "Chromium" {
    LOW_MEM "memory.trim" "Trim hidden tabs when memory is tight", "Chromium drops caches of pages you can't see, which it makes again as needed", Bool(true);
    PER_SITE "memory.perSite" "One process per site", "Tabs of the same site share memory", Bool(true);
    NO_SPARE "memory.noSpare" "No spare process", "Chromium keeps an empty page process ready; this gives it back", Bool(true);
    NO_PRERENDER "memory.noPrerender" "Don't load pages ahead", "Sites may ask for the next page to be built out of sight before you choose it; this refuses", Bool(true);
    LITE "memory.lite" "Lean mode", "Chromium's settings for small machines: smaller caches, and memory handed back sooner. The biggest saving here; the heaviest web apps run a little slower", Bool(true);
    RENDERERS "memory.renderers" "Most page processes", "0 lets Chromium choose. Different sites are still kept apart", Int(2, 0, 64, 1, "");
    JS_HEAP "memory.heap" "Largest JavaScript heap per process", "0 lets Chromium choose. Heavy web apps may need 1024 or more", Int(0, 0, 8192, 128, "MB");
    DISK_CACHE "memory.diskCache" "Largest disk cache", "0 lets Chromium choose", Int(0, 0, 10240, 64, "MB");
}
"Address field" / "Searching" {
    ENGINE "search.engine" "Search with", "Where words that aren't an address go", Choice("google", ENGINES);
    ENGINE2 "search.shift" "Shift+Enter searches with", "", Choice("duckduckgo", ENGINES);
    ENGINE_URL "search.custom" "Custom engine", "Its address, with %s for the words", Text("", "https://example.com/search?q=%s");
    SUGGEST_URL "search.customSuggest" "Custom engine's suggestions", "OpenSearch JSON, with %s for the words", Text("", "https://example.com/suggest?q=%s");
    KEYWORDS "search.keywords" "Keywords", "One a line: a word, then an address with %s. Type the word, a space and your search", List(&["w https://en.wikipedia.org/w/index.php?search=%s", "yt https://www.youtube.com/results?search_query=%s", "gh https://github.com/search?q=%s"], "w https://en.wikipedia.org/w/index.php?search=%s");
}
"Address field" / "Suggestions" {
    SUGGEST "search.suggest" "Suggestions from your search engine", "Sends what you type as you type it, never in private tabs, and never what looks like an address or a secret", Bool(false);
    SUGGEST_MS "search.suggestDelay" "Wait before asking", "", Int(120, 0, 1000, 10, "ms");
    S_HISTORY "search.history" "Suggest from history", "", Bool(true);
    S_BOOKMARKS "search.bookmarks" "Suggest from bookmarks", "", Bool(true);
    S_TABS "search.tabs" "Suggest open tabs", "", Bool(true);
    S_INLINE "search.complete" "Complete addresses as you type", "", Bool(true);
    S_ROWS "search.rows" "Rows shown", "", Int(8, 1, 20, 1, "");
}
"Pages" / "Reading" {
    ZOOM "pages.zoom" "Zoom", "For sites you haven't zoomed yourself", Int(100, 25, 500, 5, "%");
    ZOOM_SITE "pages.zoomSite" "Remember zoom for each site", "", Bool(true);
    READER_FONT "reader.font" "Reading mode font", "", Text("Georgia", "Georgia");
    READER_SIZE "reader.size" "Reading mode text size", "", Int(20, 12, 40, 1, "px");
    READER_WIDTH "reader.width" "Reading mode width", "", Int(680, 320, 1400, 20, "px");
    READER_LINE "reader.line" "Reading mode line spacing", "", Int(160, 100, 260, 5, "%");
}
"Pages" / "Behaviour" {
    JS "pages.javascript" "Run JavaScript", "Most sites need it", Bool(true);
    #[restart] AUTOPLAY "pages.autoplay" "Videos start by themselves", "", Choice("allow", &[("allow", "Yes"), ("gesture", "Only after a click")]);
    #[restart] SMOOTH "pages.smooth" "Smooth scrolling", "", Bool(true);
    #[restart] SCROLLBAR "pages.scrollbar" "Scroll bars", "", Choice("overlay", &[("overlay", "Thin, over the page"), ("default", "Windows' own")]);
    STATUS "pages.status" "Show where a link goes", "At the foot of the page, under the pointer", Bool(true);
    CTX_MENU "pages.menu" "Right-click menu on pages", "", Bool(true);
    PINCH "pages.pinch" "Pinch to zoom", "", Bool(true);
    WHEEL_ZOOM "pages.wheelZoom" "Ctrl and the wheel zoom", "", Bool(true);
    SWIPE "pages.swipe" "Swipe sideways to go back", "On a touch screen", Bool(true);
    ERROR_PAGE "pages.errors" "Chromium's error pages", "Off, a page that fails stays blank", Bool(true);
    DEVTOOLS "pages.devtools" "Developer tools", "Chromium's own", Bool(true);
    USER_AGENT "pages.userAgent" "User agent", "What sites are told you use. Empty for Chromium's own", Text("", "Mozilla/5.0 …");
    #[restart] LANG "pages.language" "Language", "Asked of sites and used in Chromium's menus, such as en-GB. Empty for Windows' own", Text("", "en-GB");
}
"Privacy" / "Blocking" {
    SHIELD "shield.on" "Block ads and trackers", "", Bool(true);
    BLOCKER "shield.engine" "Block with", "Rusearch's own reads the same filter lists and uses far less memory. uBlock Origin knows a few more tricks", Choice("ublock", &[("ublock", "uBlock Origin"), ("builtin", "Rusearch's own blocker"), ("both", "Both")]);
    SHIELD_STANDARD "shield.standard" "uBlock Origin's filter lists", "Its own, EasyList, EasyPrivacy and the lists of harmful sites, for Rusearch's own blocker. uBlock Origin brings them itself", Bool(true);
    SHIELD_SLOTS "shield.slots" "Hide the gaps ads leave", "", Bool(true);
    SHIELD_YT "shield.youtube" "Skip video ads on YouTube", "", Bool(true);
    SHIELD_EXTRA "shield.extra" "Also block", "One site a line", List(&[], "ads.example.com");
    SHIELD_LISTS "shield.lists" "Filter lists", "Addresses of hosts files or Adblock lists, one a line", List(&[], "https://example.com/hosts.txt");
    SHIELD_DAYS "shield.refresh" "Refresh filter lists every", "", Int(4, 1, 60, 1, "days");
    SHIELD_OFF "shield.paused" "Sites left alone", "Nothing is blocked on these, one a line", List(&[], "example.com");
}
"Privacy" / "Secure DNS" {
    #[restart] DNS "dns.with" "Look up sites with", "Encrypted, and refusing ads, trackers, malware and phishing before a connection is made. The service chosen sees which sites you look up. With Quad9 and Mullvad there is no falling back, so hotel sign-in pages may not open", Choice("adguard", &[("adguard", "AdGuard DNS: ads, trackers and threats"), ("nextdns", "NextDNS: your own configuration"), ("quad9", "Quad9: threats only"), ("cloudflare", "Cloudflare: threats only"), ("mullvad", "Mullvad: ads, trackers and threats"), ("custom", "Another address"), ("system", "Windows' own, unprotected")]);
    #[restart] DNS_NEXT "dns.nextdns" "NextDNS configuration ID", "Six characters, from my.nextdns.io. Your blocklists, threat protection and logs there apply here", Text("", "abc123");
    #[restart] DNS_URL "dns.custom" "Another address", "A DNS-over-HTTPS address", Text("", "https://dns.example.com/dns-query");
    #[restart] DNS_STRICT "dns.strict" "Never fall back to Windows' DNS", "Safer, but hotel and office sign-in pages may not open", Bool(false);
}
"Privacy" / "Tracking" {
    GPC "privacy.gpc" "Ask sites not to sell or share your data", "Global Privacy Control", Bool(true);
    CLICK_IDS "privacy.clickIds" "Remove tracking from links", "fbclid, gclid, utm_ and the like", Bool(true);
    HTTPS "privacy.https" "Try https first", "And fall back when a site has none", Bool(true);
    TRACKING "privacy.tracking" "Chromium's tracking prevention", "", Choice("balanced", &[("none", "Off"), ("basic", "Basic"), ("balanced", "Balanced"), ("strict", "Strict")]);
    #[restart] WEBRTC "privacy.webrtc" "Hide your local address from calls", "WebRTC uses the public route only", Bool(false);
    #[restart] PROXY "privacy.proxy" "Proxy", "Such as socks5://127.0.0.1:1080. Empty for Windows' own", Text("", "socks5://127.0.0.1:1080");
}
"Privacy" / "What is kept" {
    KEEP_HISTORY "privacy.history" "Remember history", "", Bool(true);
    HISTORY_DAYS "privacy.historyDays" "Forget history after", "0 for never", Int(0, 0, 3650, 30, "days");
    PASSWORDS "privacy.passwords" "Offer to save passwords", "Kept by Chromium, encrypted with your Windows account", Bool(true);
    AUTOFILL "privacy.autofill" "Fill in addresses and forms", "", Bool(true);
    EXIT_HISTORY "privacy.exitHistory" "Clear history on quitting", "", Bool(false);
    EXIT_COOKIES "privacy.exitCookies" "Clear cookies and site data on quitting", "Signs you out everywhere", Bool(false);
    EXIT_CACHE "privacy.exitCache" "Clear the cache on quitting", "", Bool(false);
    SMARTSCREEN "privacy.smartscreen" "Warn about dangerous sites and files", "Microsoft SmartScreen, which checks addresses with Microsoft", Bool(true);
}
"Privacy" / "Site permissions" {
    P_CAMERA "allow.camera" "Camera", "", Choice("ask", PERM);
    P_MIC "allow.microphone" "Microphone", "", Choice("ask", PERM);
    P_LOCATION "allow.location" "Location", "", Choice("ask", PERM);
    P_NOTIFY "allow.notifications" "Notifications", "", Choice("ask", PERM);
    P_CLIPBOARD "allow.clipboard" "Reading the clipboard", "", Choice("ask", PERM);
    P_SENSORS "allow.sensors" "Motion sensors", "", Choice("allow", PERM);
    P_FILES "allow.files" "Editing files on this PC", "", Choice("ask", PERM);
    P_DOWNLOADS "allow.downloads" "Several downloads at once", "", Choice("ask", PERM);
    P_FONTS "allow.fonts" "Seeing your fonts", "", Choice("ask", PERM);
    P_MIDI "allow.midi" "MIDI devices", "", Choice("ask", PERM);
    P_WINDOWS "allow.windows" "Arranging windows on your screens", "", Choice("ask", PERM);
}
"Chromium" / "Engine" {
    #[restart] CHANNEL "engine.channel" "Chromium from", "Windows keeps it up to date", Choice("stable", &[("stable", "Stable"), ("beta", "Edge Beta, if installed"), ("dev", "Edge Dev, if installed"), ("canary", "Edge Canary, if installed")]);
    #[restart] RUNTIME "engine.folder" "Own copy of Chromium", "A WebView2 fixed-version folder to use instead. You then update it yourself", Folder("");
    #[restart] GPU "engine.gpu" "Use the graphics card", "Off if pages flicker or stay blank", Bool(true);
    #[restart] EXTENSIONS "engine.extensions" "Extensions", "The ad blocker needs them too; without, a slower one is used", Bool(true);
    WARM "engine.warm" "Keep a page ready", "New tabs load a little sooner, for about 30 MB", Bool(false);
}
"Chromium" / "Flags" {
    #[restart] FEATURES_ON "engine.enable" "Features to turn on", "Chromium feature names, one a line", List(&[], "ParallelDownloading");
    #[restart] FEATURES_OFF "engine.disable" "Features to turn off", "", List(&[], "");
    #[restart] ARGS "engine.args" "Command line", "Any Chromium switch, one a line", List(&[], "--force-device-scale-factor=1.25");
}
}

thread_local! {
    static VALS: RefCell<Vec<Val>> = RefCell::new(DEFS.iter().map(|d| default_of(&d.kind)).collect());
}

pub fn default_of(k: &Kind) -> Val {
    match *k {
        Bool(b) => Val::B(b),
        Int(d, ..) => Val::I(d),
        Text(d, _) | Choice(d, _) | Color(d) | Folder(d) | File(d) => Val::S(d.into()),
        List(d, _) => Val::L(d.iter().map(|s| s.to_string()).collect()),
    }
}

pub fn def(k: K) -> &'static Def { &DEFS[k as usize] }
pub fn find(key: &str) -> Option<K> { DEFS.iter().position(|d| d.key == key).map(|i| KEYS[i]) }

pub fn get(k: K) -> Val { VALS.with_borrow(|v| v[k as usize].clone()) }
pub fn b(k: K) -> bool { VALS.with_borrow(|v| matches!(v[k as usize], Val::B(true))) }
pub fn i(k: K) -> i64 { VALS.with_borrow(|v| if let Val::I(n) = v[k as usize] { n } else { 0 }) }
pub fn s(k: K) -> Arc<str> { VALS.with_borrow(|v| if let Val::S(s) = &v[k as usize] { s.clone() } else { "".into() }) }
pub fn l(k: K) -> Arc<[String]> { VALS.with_borrow(|v| if let Val::L(l) = &v[k as usize] { l.clone() } else { Arc::new([]) }) }
pub fn is(k: K, want: &str) -> bool { VALS.with_borrow(|v| matches!(&v[k as usize], Val::S(s) if **s == *want)) }
/// 0xRRGGBB, or None when left automatic.
pub fn color(k: K) -> Option<u32> { parse_color(&s(k)) }

pub fn parse_color(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() { return None; }
    u32::from_str_radix(h, 16).ok()
}

/// Reads a JSON value for a setting, refusing the wrong type and clamping numbers.
pub fn check(k: K, v: &Value) -> Result<Val, String> {
    let d = def(k);
    let wrong = || format!("{}: not a valid value", d.title);
    Ok(match d.kind {
        Bool(_) => Val::B(v.as_bool().ok_or_else(wrong)?),
        Int(_, min, max, ..) => Val::I(v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)).ok_or_else(wrong)?.clamp(min, max)),
        Text(..) | Folder(_) | File(_) => Val::S(v.as_str().ok_or_else(wrong)?.trim().into()),
        Color(_) => {
            let s = v.as_str().ok_or_else(wrong)?.trim();
            if !s.is_empty() && parse_color(s).is_none() { return Err(format!("{}: a colour looks like #2f6fed", d.title)); }
            Val::S(s.to_ascii_lowercase().into())
        }
        Choice(_, of) => {
            let s = v.as_str().ok_or_else(wrong)?;
            if !of.iter().any(|(id, _)| *id == s) { return Err(wrong()); }
            Val::S(s.into())
        }
        List(..) => Val::L(v.as_array().ok_or_else(wrong)?.iter().filter_map(|x| x.as_str()).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()),
    })
}

/// Sets one. Ok(true) when it changed something. The caller saves and applies.
pub fn set(k: K, v: &Value) -> Result<bool, String> {
    let v = check(k, v)?;
    Ok(put(k, v))
}
pub fn put(k: K, v: Val) -> bool {
    VALS.with_borrow_mut(|all| { let old = &mut all[k as usize]; let changed = *old != v; *old = v; changed })
}
pub fn reset(k: K) -> bool { put(k, default_of(&def(k).kind)) }

pub fn to_value(v: &Val) -> Value {
    match v { Val::B(b) => json!(b), Val::I(i) => json!(i), Val::S(s) => json!(&**s), Val::L(l) => json!(&**l) }
}

/// Loads `{key: value}`. Unknown keys and wrong values are skipped and reported.
pub fn load(map: &Map<String, Value>) -> Vec<String> {
    let mut bad = vec![];
    for (key, v) in map {
        // What earlier versions kept for search://name.
        let v = &v.as_str().map_or_else(|| v.clone(), |s| json!(crate::address::moved(s)));
        match find(key) {
            Some(k) => if let Err(e) = set(k, v) { bad.push(e) },
            None => bad.push(format!("{key}: no such setting")),
        }
    }
    bad
}

/// Only what differs from the defaults.
pub fn dump() -> Map<String, Value> {
    VALS.with_borrow(|v| DEFS.iter().zip(v).filter(|(d, v)| **v != default_of(&d.kind)).map(|(d, v)| (d.key.to_string(), to_value(v))).collect())
}

/// What the Settings page draws itself from.
pub fn schema() -> Value {
    VALS.with_borrow(|v| Value::Array(DEFS.iter().zip(v).map(|(d, v)| {
        let mut o = json!({ "key": d.key, "page": d.page, "group": d.group, "title": d.title, "detail": d.detail,
            "restart": d.restart, "value": to_value(v), "default": to_value(&default_of(&d.kind)) });
        let extra = match d.kind {
            Bool(_) => json!({"type": "bool"}),
            Int(_, min, max, step, unit) => json!({"type": "int", "min": min, "max": max, "step": step, "unit": unit}),
            Text(_, hint) => json!({"type": "text", "hint": hint}),
            Choice(_, of) => json!({"type": "choice", "options": of.iter().map(|(a, b)| json!([a, b])).collect::<Vec<_>>()}),
            Color(_) => json!({"type": "color"}),
            Folder(_) => json!({"type": "folder"}),
            File(_) => json!({"type": "file"}),
            List(_, hint) => json!({"type": "list", "hint": hint}),
        };
        o.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        o
    }).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_unique_and_defaults_are_valid() {
        let mut seen = std::collections::HashSet::new();
        for (i, d) in DEFS.iter().enumerate() {
            assert!(seen.insert(d.key), "{} twice", d.key);
            assert_eq!(KEYS[i] as usize, i);
            assert_eq!(check(KEYS[i], &to_value(&default_of(&d.kind))), Ok(default_of(&d.kind)), "{}", d.key);
            assert!(!d.title.is_empty());
        }
    }
    #[test]
    fn our_pages_kept_at_the_old_address_are_read_as_ours() {
        let m = json!({"start.home": "https://search.invalid/bookmarks", "engine.args": ["https://search.invalid/x"]});
        assert!(load(m.as_object().unwrap()).is_empty());
        assert_eq!((&*s(K::HOMEPAGE), &l(K::ARGS)[0][..]), ("search://bookmarks", "https://search.invalid/x"));
    }

    #[test]
    fn dump_holds_only_changes_and_loads_back() {
        assert!(dump().is_empty());
        assert_eq!(set(K::ROW_H, &json!(9999)), Ok(true));
        set(K::ENGINE, &json!("kagi")).unwrap();
        assert!(set(K::ENGINE, &json!("nope")).is_err());
        assert!(set(K::C_ACCENT, &json!("red")).is_err());
        let d = dump();
        assert_eq!(d.len(), 2);
        assert_eq!(d["size.row"], json!(60));
        reset(K::ROW_H); reset(K::ENGINE);
        assert!(load(&d).is_empty());
        assert_eq!(i(K::ROW_H), 60);
        assert_eq!(load(json!({"x": 1, "size.row": "tall"}).as_object().unwrap()).len(), 2);
    }
}
