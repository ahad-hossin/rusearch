# Third-party software

Rusearch is MIT licensed. These are separate programs, shipped beside it as the
unmodified zip files their authors released, in `extensions/`. They are not part of
`rusearch.exe`; it unpacks them and asks Chromium to load them.

| | uBlock Origin | uBlock Origin Lite |
| --- | --- | --- |
| File | `ublock.zip` | `ublock-lite.zip` |
| Version | 1.78.0 | 2026.1218.1630 |
| Author | Raymond Hill and contributors | Raymond Hill and contributors |
| Licence | GPL-3.0 (`uBlock0.chromium/LICENSE.txt` in the zip) | GPL-3.0 (`LICENSE.txt` in the zip) |
| Released at | https://github.com/gorhill/uBlock/releases/download/1.78.0/uBlock0_1.78.0.chromium.zip | https://github.com/uBlockOrigin/uBOL-home/releases/download/2026.1218.1630/uBOLite_2026.1218.1630.chromium.zip |
| Source code | https://github.com/gorhill/uBlock/tree/1.78.0 | https://github.com/uBlockOrigin/uBOL-home and https://github.com/gorhill/uBlock (`platform/mv3`) |
| SHA-256 | `7f2eed1dd9ad6e8d50b7dedfd483c476afa4ae7284cf1dac00472f6460eeb50e` | `2d2e82a714af645f79a7701dc145f4a0bbf75f966df007bc3830b123f62b14c7` |

Both zips also hold filter lists and libraries under their own licences, included there.
`tools/fetch-ublock.ps1` and `tools/fetch-ublock.sh` download and verify both files.

## Filter lists

Rusearch's own blocker (`Block with` in Settings) reads filter lists as data: uBlock Origin's own (GPL-3.0), EasyList and
EasyPrivacy (GPL-3.0 or CC BY-SA 3.0), the URLhaus filter (MIT and CC0) and Peter Lowe's list. The first copy is taken out of
`ublock.zip`, later ones are fetched from their publishers. None is part of `rusearch.exe`. The code that carries them out, in
`src/filters.rs` and `assets/shield/`, is Rusearch's own and holds no code of uBlock Origin; the names of the scripts the
lists call for are uBlock Origin's.
