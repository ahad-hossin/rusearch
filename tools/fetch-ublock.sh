#!/bin/sh
# Downloads uBlock Origin's official releases, unmodified, into ./extensions (or $1).
# Versions and sums are also in src/ubo.rs and THIRD-PARTY.md: change all of them together.
set -eu
out=${1:-extensions}
mkdir -p "$out"
get() { # file, url, sha256
    ok() { echo "$2  $1" | sha256sum -c - >/dev/null 2>&1; }
    if ok "$out/$1" "$3"; then echo "$1: already there"; return; fi
    curl -fsSL --retry 3 -o "$out/$1.part" "$2"
    if ! ok "$out/$1.part" "$3"; then rm -f "$out/$1.part"; echo "$1: the sha256 does not match" >&2; exit 1; fi
    mv "$out/$1.part" "$out/$1"; echo "$1: verified"
}
get ublock.zip https://github.com/gorhill/uBlock/releases/download/1.78.0/uBlock0_1.78.0.chromium.zip 7f2eed1dd9ad6e8d50b7dedfd483c476afa4ae7284cf1dac00472f6460eeb50e
get ublock-lite.zip https://github.com/uBlockOrigin/uBOL-home/releases/download/2026.1218.1630/uBOLite_2026.1218.1630.chromium.zip 2d2e82a714af645f79a7701dc145f4a0bbf75f966df007bc3830b123f62b14c7
