//! Extensions straight from the Chrome and Edge stores.
//!
//! An extension's id is the first sixteen bytes of the SHA-256 of its public
//! key. So a package must carry a key that hashes to the id asked for and a
//! signature by that key over everything in it, or it is refused.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::ffi::c_void;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use windows::Win32::Security::Cryptography::*;

const MAX_FILES: usize = 30_000;
const MAX_BYTES: u64 = 512 << 20;
const MAX_JSON: u64 = 8 << 20;

fn is_id(s: &str) -> bool { s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b)) }

/// The id in a Chrome Web Store or Edge Add-ons link, or a bare id.
pub fn store_id(text: &str) -> Option<String> {
    let text = text.trim();
    let bare = text.to_ascii_lowercase();
    if is_id(&bare) { return Some(bare); }
    let rest = bare.strip_prefix("https://").or_else(|| bare.strip_prefix("http://")).unwrap_or(&bare);
    let rest = rest.split(['?', '#']).next()?;
    let path = rest.strip_prefix("chromewebstore.google.com/detail/")
        .or_else(|| rest.strip_prefix("chrome.google.com/webstore/detail/"))
        .or_else(|| rest.strip_prefix("microsoftedge.microsoft.com/addons/detail/"))?;
    // The id comes alone or after the extension's name, never further in.
    path.split('/').take(2).find(|p| is_id(p)).map(str::to_string)
}

pub fn download_url(id: &str, chromium_version: &str) -> String {
    format!("https://clients2.google.com/service/update2/crx?response=redirect&prodversion={chromium_version}&acceptformat=crx3&x=id%3D{id}%26installsource%3Dondemand%26uc")
}
/// The same from Edge's store, which has ids of its own.
pub fn edge_url(id: &str, chromium_version: &str) -> String {
    format!("https://edge.microsoft.com/extensionwebstorebase/v1/crx?response=redirect&prodversion={chromium_version}&x=id%3D{id}%26installsource%3Dondemand%26uc")
}

/// Checks a package and unpacks it into `dest`, which is replaced whole.
/// Answers with the extension's name.
pub fn unpack(crx: &[u8], expect_id: &str, dest: &Path) -> Result<String, String> {
    let (zip, key) = verified(crx, expect_id)?;
    let parent = dest.parent().ok_or("There is nowhere to put the extension")?;
    let base = dest.file_name().and_then(|n| n.to_str()).ok_or("There is nowhere to put the extension")?;
    let disk = |e: std::io::Error| format!("The extension couldn't be saved: {e}");
    fs::create_dir_all(parent).map_err(disk)?;
    let sibling = |what: &str| parent.join(format!("{base}.{what}-{}", std::process::id()));
    let (tmp, old) = (Scratch(sibling("new")), Scratch(sibling("old")));
    let _ = fs::remove_dir_all(&tmp.0);
    let _ = fs::remove_dir_all(&old.0);
    fs::create_dir_all(&tmp.0).map_err(disk)?;
    extract(zip, &tmp.0)?;
    adopt_key(&tmp.0, key)?;
    let had = dest.exists();
    if had { fs::rename(dest, &old.0).map_err(disk)?; }
    if let Err(e) = fs::rename(&tmp.0, dest) {
        if had { let _ = fs::rename(&old.0, dest); }
        return Err(disk(e));
    }
    Ok(manifest_name(dest))
}

/// A folder that is gone once done with, however that comes.
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn letters(hash: &[u8]) -> String {
    hash.iter().take(16).flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

/// The length-delimited fields of a protobuf message; None if malformed.
fn fields(b: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let x = *b.get(*i)?;
            *i += 1;
            v |= ((x & 0x7f) as u64) << shift;
            if x & 0x80 == 0 { return Some(v); }
        }
        None
    }
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        let key = varint(b, &mut i)?;
        match key & 7 {
            0 => { varint(b, &mut i)?; }
            1 => i = i.checked_add(8)?,
            5 => i = i.checked_add(4)?,
            2 => {
                let n = usize::try_from(varint(b, &mut i)?).ok()?;
                let end = i.checked_add(n)?;
                out.push((key >> 3, b.get(i..end)?));
                i = end;
            }
            _ => return None,
        }
    }
    (i == b.len()).then_some(out)
}

/// The zip inside and the public key the id comes from.
fn verified<'a>(crx: &'a [u8], id: &str) -> Result<(&'a [u8], &'a [u8]), String> {
    const NOT: &str = "What came back isn't a Chromium extension";
    const BAD: &str = "The extension's signature doesn't hold up";
    if crx.is_empty() { return Err("The store has nothing for that extension. It may have been taken down, or need another version of Chromium".into()); }
    let le = |at: usize| crx.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if !crx.starts_with(b"Cr24") || le(4) != Some(3) { return Err(NOT.into()); }
    let end = (le(8).ok_or(NOT)? as usize).checked_add(12).ok_or(NOT)?;
    let header = fields(crx.get(12..end).ok_or(NOT)?).ok_or(NOT)?;
    let zip = &crx[end..];
    let signed = header.iter().find(|f| f.0 == 10000).ok_or(BAD)?.1;
    let named = fields(signed).ok_or(BAD)?.iter().find(|f| f.0 == 1).map(|f| f.1).ok_or(BAD)?;
    if named.len() != 16 || letters(named) != id { return Err(BAD.into()); }

    let mut hash = Sha256::new();
    hash.update(b"CRX3 SignedData\0");
    hash.update((signed.len() as u32).to_le_bytes());
    hash.update(signed);
    hash.update(zip);
    let hash = hash.finalize();

    // 2 holds RSA proofs, 3 ECDSA ones. The stores add proofs of their own; only the id's key counts.
    for (kind, proof) in header.iter().filter(|f| f.0 == 2 || f.0 == 3) {
        let Some(proof) = fields(proof) else { continue };
        let part = |n| proof.iter().find(|f| f.0 == n).map(|f| f.1);
        let (Some(key), Some(signature)) = (part(1), part(2)) else { continue };
        if letters(&Sha256::digest(key)) == id && signature_holds(key, signature, &hash, *kind == 2) { return Ok((zip, key)); }
    }
    Err(BAD.into())
}

fn signature_holds(spki: &[u8], signature: &[u8], hash: &[u8], rsa: bool) -> bool {
    unsafe {
        let mut size = 0u32;
        if CryptDecodeObjectEx(X509_ASN_ENCODING, X509_PUBLIC_KEY_INFO, spki, 0, None, None, &mut size).is_err() { return false; }
        // u64s, because the structure at its start needs the alignment.
        let mut info = vec![0u64; (size as usize).div_ceil(8)];
        if CryptDecodeObjectEx(X509_ASN_ENCODING, X509_PUBLIC_KEY_INFO, spki, 0, None, Some(info.as_mut_ptr().cast::<c_void>()), &mut size).is_err() { return false; }
        let info = info.as_ptr().cast::<CERT_PUBLIC_KEY_INFO>();
        let oid = (*info).Algorithm.pszObjId;
        let want: &[u8] = if rsa { b"1.2.840.113549.1.1.1" } else { b"1.2.840.10045.2.1" };
        if oid.is_null() || oid.as_bytes() != want { return false; }
        let mut key = BCRYPT_KEY_HANDLE::default();
        if CryptImportPublicKeyInfoEx2(X509_ASN_ENCODING, info, CRYPT_IMPORT_PUBLIC_KEY_FLAGS(0), None, &mut key).is_err() { return false; }
        let ok = if rsa {
            let pad = BCRYPT_PKCS1_PADDING_INFO { pszAlgId: BCRYPT_SHA256_ALGORITHM };
            BCryptVerifySignature(key, Some((&pad as *const BCRYPT_PKCS1_PADDING_INFO).cast()), hash, signature, BCRYPT_PAD_PKCS1).is_ok()
        } else {
            raw_ecdsa(signature).is_some_and(|raw| BCryptVerifySignature(key, None, hash, &raw, BCRYPT_FLAGS(0)).is_ok())
        };
        let _ = BCryptDestroyKey(key);
        ok
    }
}

/// CNG wants r and s side by side, 32 bytes each (CRX3 uses P-256 only);
/// the package has them as DER.
fn raw_ecdsa(der: &[u8]) -> Option<[u8; 64]> {
    let body = der.strip_prefix(&[0x30])?;
    let (&n, body) = body.split_first()?;
    if n as usize != body.len() || n > 127 { return None; }
    let mut out = [0; 64];
    let mut rest = body;
    for half in out.chunks_mut(32) {
        let (&n, after) = rest.strip_prefix(&[2])?.split_first()?;
        let mut int = after.get(..n as usize)?;
        rest = &after[n as usize..];
        while let [0, tail @ ..] = int { int = tail; }
        half.get_mut(32usize.checked_sub(int.len())?..)?.copy_from_slice(int);
    }
    rest.is_empty().then_some(out)
}

/// A name from the zip as a path that stays inside, on Windows' terms.
pub(crate) fn safe(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.trim_end_matches('/').split('/') {
        let stem = part.split('.').next()?.trim_end().to_ascii_uppercase();
        let device = matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.chars().count() == 4 && stem.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c)));
        if part.is_empty() || device || part.ends_with(['.', ' ']) || part.contains(|c: char| c < ' ' || r#"\:*?"<>|"#.contains(c)) { return None; }
        out.push(part);
    }
    Some(out)
}

fn extract(zip: &[u8], into: &Path) -> Result<(), String> {
    const BROKEN: &str = "The extension is damaged";
    let mut z = zip::ZipArchive::new(Cursor::new(zip)).map_err(|_| BROKEN)?;
    if z.len() > MAX_FILES { return Err("The extension is too big".into()); }
    let mut left = MAX_BYTES;
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(|_| BROKEN)?;
        let path = safe(f.name()).ok_or("The extension holds a file name that isn't allowed")?;
        if f.unix_mode().is_some_and(|m| !matches!(m & 0o170000, 0 | 0o100000 | 0o040000)) { return Err("The extension holds a link, which isn't allowed".into()); }
        // Chromium refuses to load a folder holding its own `_metadata`.
        let top = path.iter().next().and_then(|p| p.to_str()).unwrap_or("");
        if top.eq_ignore_ascii_case("_metadata") || top == "__MACOSX" { continue; }
        let to = into.join(&path);
        let disk = |e: std::io::Error| format!("The extension couldn't be saved: {e}");
        if f.is_dir() { fs::create_dir_all(&to).map_err(disk)?; continue; }
        if let Some(p) = to.parent() { fs::create_dir_all(p).map_err(disk)?; }
        // Counted as they come out: the size a zip states may be a lie.
        let mut out = fs::File::create(&to).map_err(disk)?;
        let n = std::io::copy(&mut (&mut f).take(left + 1), &mut out).map_err(|e| if e.kind() == std::io::ErrorKind::StorageFull { disk(e) } else { BROKEN.into() })?;
        left = left.checked_sub(n).ok_or("The extension is too big")?;
    }
    Ok(())
}

/// Reads JSON as Chromium does: a byte order mark and `//` or `/* */` comments are fine.
pub(crate) fn read_json(path: &Path) -> Option<Map<String, Value>> {
    let mut text = Vec::new();
    fs::File::open(path).ok()?.take(MAX_JSON).read_to_end(&mut text).ok()?;
    let mut b = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
    let mut plain = Vec::with_capacity(b.len());
    let mut quoted = false;
    while let Some((&c, rest)) = b.split_first() {
        if !quoted && b.starts_with(b"//") { b = &b[memchr::memchr(b'\n', b).unwrap_or(b.len())..]; continue; }
        if !quoted && b.starts_with(b"/*") { b = memchr::memmem::find(&b[2..], b"*/").map_or(&[], |e| &b[e + 4..]); continue; }
        if quoted && c == b'\\' && !rest.is_empty() { plain.extend_from_slice(&b[..2]); b = &b[2..]; continue; }
        quoted ^= c == b'"';
        plain.push(c);
        b = rest;
    }
    match serde_json::from_slice(&plain) { Ok(Value::Object(m)) => Some(m), _ => None }
}

/// Unpacked, an extension's id would come from its path; `key` keeps the store's.
fn adopt_key(dir: &Path, key: &[u8]) -> Result<(), String> {
    let path = dir.join("manifest.json");
    let mut m = read_json(&path).ok_or("The extension has no readable manifest")?;
    if m.contains_key("theme") { return Err("That is a theme. Rusearch's own colours are in Settings".into()); }
    m.insert("key".into(), base64(key).into());
    let text = serde_json::to_vec(&m).map_err(|e| e.to_string())?;
    fs::write(&path, text).map_err(|e| format!("The extension couldn't be saved: {e}"))
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 { s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }); }
    }
    s
}

/// What an unpacked extension calls itself; its folder's name if it doesn't say.
pub fn manifest_name(dir: &Path) -> String {
    let found = read_json(&dir.join("manifest.json")).and_then(|m| {
        let name = m.get("name")?.as_str()?.trim().to_string();
        let Some(key) = name.strip_prefix("__MSG_").and_then(|n| n.strip_suffix("__")) else { return Some(name) };
        let locale = m.get("default_locale")?.as_str()?;
        if !locale.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') { return None; }
        let messages = read_json(&dir.join("_locales").join(locale).join("messages.json"))?;
        let (_, m) = messages.iter().find(|(k, _)| k.eq_ignore_ascii_case(key))?;
        Some(m.get("message")?.as_str()?.trim().to_string())
    });
    found.filter(|n| !n.is_empty()).unwrap_or_else(|| dir.file_name().map_or_else(|| "Extension".into(), |n| n.to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSA: &[u8] = include_bytes!("../assets/shield/test/rsa.crx");
    const EC: &[u8] = include_bytes!("../assets/shield/test/ec.crx");
    const SLIP: &[u8] = include_bytes!("../assets/shield/test/slip.crx");
    const LINK: &[u8] = include_bytes!("../assets/shield/test/link.crx");
    const IDS: &str = include_str!("../assets/shield/test/ids.txt");
    fn id(n: usize) -> &'static str { IDS.lines().nth(n).unwrap() }
    fn temp(n: &str) -> Scratch { Scratch(std::env::temp_dir().join(format!("rusearch-crx-{n}-{}", std::process::id()))) }

    #[test]
    fn ids() {
        let i = "cjpalhdlnbpafiamejdnhcphjbkeiagm";
        for t in [i, "https://chromewebstore.google.com/detail/ublock-origin/cjpalhdlnbpafiamejdnhcphjbkeiagm?hl=en", "chromewebstore.google.com/detail/cjpalhdlnbpafiamejdnhcphjbkeiagm",
            "https://chrome.google.com/webstore/detail/x/cjpalhdlnbpafiamejdnhcphjbkeiagm/related", "https://microsoftedge.microsoft.com/addons/detail/x/cjpalhdlnbpafiamejdnhcphjbkeiagm", " CJPALHDLNBPAFIAMEJDNHCPHJBKEIAGM "] {
            assert_eq!(store_id(t).as_deref(), Some(i), "{t}");
        }
        for t in ["", "https://evil.example/detail/cjpalhdlnbpafiamejdnhcphjbkeiagm", "cjpalhdlnbpafiamejdnhcphjbkeiagz", "https://chromewebstore.google.com/search/cjpalhdlnbpafiamejdnhcphjbkeiagm", "é"] {
            assert_eq!(store_id(t), None, "{t}");
        }
    }
    #[test]
    fn unpacks_signed() {
        for (crx, id, n) in [(RSA, id(0), "rsa"), (EC, id(1), "ec")] {
            let t = temp(n);
            let dest = t.0.join("ext");
            assert_eq!(unpack(crx, id, &dest).unwrap(), "Héllo test");
            assert_eq!(unpack(crx, id, &dest).unwrap(), "Héllo test");
            assert!(!dest.join("_metadata").exists());
            assert_eq!(fs::read(dest.join("js/a.js")).unwrap(), b"// a\n");
            let m = read_json(&dest.join("manifest.json")).unwrap();
            assert!(m["key"].as_str().unwrap().starts_with("M"));
            assert_eq!(m["homepage_url"], "https://example.com/");
            assert_eq!(fs::read_dir(&t.0).unwrap().count(), 1);
        }
    }
    #[test]
    fn refuses_tampered() {
        let t = temp("bad");
        let dest = t.0.join("ext");
        assert!(unpack(RSA, id(1), &dest).unwrap_err().contains("signature"));
        assert!(unpack(b"", id(0), &dest).is_err());
        assert!(unpack(b"PK\x03\x04aaaaaaaaaaaaa", id(0), &dest).is_err());
        for (crx, id) in [(RSA, id(0)), (EC, id(1))] {
            for at in (0..crx.len()).step_by(7).chain([crx.len() - 1]) {
                let mut c = crx.to_vec();
                c[at] ^= 1;
                // The second proof in the RSA file is not the one that counts.
                if unpack(&c, id, &dest).is_ok() { assert!(crx == RSA && (12..1200).contains(&at), "{at}"); let _ = fs::remove_dir_all(&dest); }
            }
            for n in 0..200 { assert!(unpack(&crx[..crx.len() * n / 200], id, &dest).is_err()); }
        }
        assert!(!dest.exists());
    }
    #[test]
    fn refuses_escapes() {
        let t = temp("slip");
        assert!(unpack(SLIP, id(0), &t.0.join("e")).unwrap_err().contains("file name"));
        assert!(unpack(LINK, id(0), &t.0.join("e")).unwrap_err().contains("link"));
        assert_eq!(fs::read_dir(&t.0).unwrap().count(), 0);
        for bad in ["../x", "a/../b", "/x", "C:/x", "C:x", "a\\..\\b", "a//b", "nul", "Con.txt", "com1.js", "a:b", "a.", "a ", "", "x\0y"] { assert_eq!(safe(bad), None, "{bad}"); }
        for good in ["a/b.js", "commons.js", "_locales/en/messages.json", "...x", "dir/", "comé"] { assert!(safe(good).is_some(), "{good}"); }
    }
    #[test]
    fn base64_pads() {
        assert_eq!([base64(b"M"), base64(b"Ma"), base64(b"Man"), base64(b"")], ["TQ==", "TWE=", "TWFu", ""]);
    }
}
