# Rusearch

A small, quiet web browser for Windows, written in Rust on top of Chromium. It is a rework of
[Search](https://github.com/driceroland/Search), a Mac browser by driceroland, with its ideas rebuilt for Windows
rather than its code translated.

The program is about 2 MB. Chromium comes from WebView2, which Windows 10 and 11 already have and keep up to date,
so there is no second copy of it on disk or in memory. Everything around the page is drawn natively; no web page
runs behind the tabs, the address field or an empty tab.

## Starting it

Unpack the download and run `rusearch.exe`. Keep the `extensions` folder beside it: that is where uBlock Origin is.
Your data goes to `%LOCALAPPDATA%\Rusearch`, or to a folder called `data` beside the program if you make one.

## What it does

- Tabs down the side or across the top, pins, split view with up to four pages, profiles, private tabs. A button hides the tabs
  at the side (`Ctrl+Shift+S`)
- Profiles are switched in the same window, from the avatar on the toolbar or with `Ctrl+Alt+Up` / `Down`. Each can have its own
  sign-ins, tabs, bookmarks, history and extensions, and a colour or picture. Settings, shortcuts, per-site changes and downloads
  are shared. Removing a profile deletes for good what no other profile shares; the first can't be removed
- The address field is as wide as the toolbar. `Address in the middle` brings the narrow one back
- A bookmark bar, hidden while there are no bookmarks: folders open as menus, `»` holds what doesn't fit. `Ctrl+Shift+B`
- Extensions have icons on the toolbar, with their popups, and a puzzle button lists them. The limits: one that only reacts to a
  click on its icon, without a popup, opens its options instead; there are no number badges; one whose background page asks for
  the active tab itself may get the wrong one; one loaded from a folder before this version shows its icon only after being
  added again
- One field for addresses, searches, open tabs, bookmarks, history and commands (`Ctrl+L`, `Ctrl+K`)
- Link previews: `Alt` and a click opens the page in a card over the one you're on. Close it, keep it as a tab, or put it beside
  the page. `Settings › Tabs › Previews` can make it a plain click, for other sites or for every link
- Movement you can speed up, slow down or turn off. It follows Windows' own animation setting
- Reading mode, darkening, hiding parts of a page, your own CSS and JavaScript for a site, floating video
- History, bookmarks (with import), downloads, extensions from the Chrome Web Store
- Every setting is on `search://settings`, can be edited as text there, and lives in `settings.json`. Every shortcut can be changed

## Blocking

- **uBlock Origin** is included, unmodified, and on from the start. The original is tried first. Chromium is dropping
  the kind of extension it is, so if your version refuses it, uBlock Origin Lite, by the same author, takes its place.
  Settings › Privacy says which one is running. Rusearch's own blocker covers the first pages.
- **Rusearch's own blocker** is the other choice, under `Block with`. It reads the filter lists uBlock Origin starts with,
  turns what concerns requests into rules for Chromium's network stack, and disarms anti-blocker scripts before a page
  runs. Nothing of it runs in the background. What Chromium's rules can't express, uBlock Origin still does better: looking
  up the real name behind a disguised tracker, rewriting what a server answers, and a few hundred expressions too large
  for Chromium. It has no element-by-element log either.
- **Secure DNS** goes to AdGuard DNS at first, which refuses ads, trackers, malware and phishing before a connection is
  made. For NextDNS, choose it in Settings and enter your configuration ID. Quad9, Cloudflare, Mullvad, any other address, or
  Windows' own DNS can be chosen too. The service you choose can see which sites you look up. On a PC managed by an organisation Chromium ignores this.
- Global Privacy Control, removal of click IDs from links, and HTTPS first

## Memory

A page is kept rather than reloaded. A tab left for two minutes is paused: it stops running and stays loaded as it was, while
Windows takes most of it out of RAM. Going back takes about a tenth of a second longer. When the PC runs out of memory a page is
unloaded: one at a time, the one longest out of use first, never one with something typed in it, in private, or playing sound.
Pointing at a tab wakes it before you click.
After a restart, tabs load as you open them.

Pages of one site share a process, and Chromium runs in its lean mode, meant for small machines.

Ten test sites, all kept loaded, in Chrome 159 on Linux (private memory, medians, few runs; not yet measured on Windows):

| | 1 page | 5 | 10 |
|---|---|---|---|
| Chromium as it comes | 510 MB | 944 MB | 1522 MB |
| With Rusearch's switches | 395 MB | 678 MB | 828 MB |

The price is that scripts
which allocate a great deal run slower, by about half in one test. Turn `Lean mode` off if a heavy web app feels slow.

`Settings › Memory` has the times, the most pages kept loaded, and Chromium's own limits. Rusearch's own blocker
uses less memory than uBlock Origin; change `Block with` if that matters more to you.

## Not carried over from Search

iCloud and Handoff, Keychain and Apple Passwords, the AI features and translation.

## Building

With Rust (MSVC) and the Windows SDK:

    cargo build --release
    ./tools/fetch-ublock.ps1 target/release/extensions
    cargo test
    node tests/e2e.mjs target/release/rusearch.exe
    node tests/popup.mjs target/release/rusearch.exe
    node tests/profiles.mjs target/release/rusearch.exe
    node tests/scheme.mjs target/release/rusearch.exe

## Licence

MIT, as the original; its notice is in `LICENSE`. uBlock Origin is GPL-3.0 and shipped as a separate file: see `THIRD-PARTY.md`.
