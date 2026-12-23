//! uBlock Origin, shipped unmodified beside the program in `extensions\`.
//!
//! The original is a Manifest V2 extension. Google's Chromium no longer takes
//! those, and Microsoft's says so for each version, so the original is offered
//! first wherever the engine still has a switch for it. If Chromium turns it
//! down, `refused` is called and uBlock Origin Lite takes its place until the
//! engine's next major version.

use crate::settings::{b, is, K};
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq)]
pub struct Choice {
    /// As Chromium lists it.
    pub name: &'static str,
    pub version: &'static str,
    /// Never changes between versions: Chromium takes the extension's id, and so its saved settings, from the folder.
    pub dir_name: &'static str,
    /// The zip in `extensions\`.
    pub file: &'static str,
    pub sha256: &'static str,
}

// tools/fetch-ublock.* and THIRD-PARTY.md carry the same versions and sums.
pub static ORIGINAL: Choice = Choice {
    name: "uBlock Origin", version: "1.78.0", dir_name: "ublock", file: "ublock.zip",
    sha256: "7f2eed1dd9ad6e8d50b7dedfd483c476afa4ae7284cf1dac00472f6460eeb50e",
};
pub static LITE: Choice = Choice {
    name: "uBlock Origin Lite", version: "2026.1218.1630", dir_name: "ublock-lite", file: "ublock-lite.zip",
    sha256: "2d2e82a714af645f79a7701dc145f4a0bbf75f966df007bc3830b123f62b14c7",
};

// Not `ublock.refused`: earlier versions wrote that when it was only bad timing.
const REFUSED: &str = "ublock.no";

/// Which one to load into this engine. None when it is too old for either.
pub fn bundled(dest_root: &Path, engine_major: u32) -> Option<&'static Choice> {
    let no = std::fs::read_to_string(dest_root.join(REFUSED)).is_ok_and(|m| m.trim() == engine_major.to_string());
    // 151 to 154 have no switch left for Manifest V2; Edge brought its own back in 155.
    if engine_major >= 119 && !(151..=154).contains(&engine_major) && !no { return Some(&ORIGINAL); }
    (engine_major >= 128).then_some(&LITE)
}

/// The original failed to load, or is listed but not enabled. `bundled` now gives Lite.
pub fn refused(dest_root: &Path, engine_major: u32) -> io::Result<()> {
    std::fs::create_dir_all(dest_root)?;
    std::fs::write(dest_root.join(REFUSED), engine_major.to_string())
}

/// The folder to hand to AddBrowserExtension, unpacked on first use and after an
/// update. None when nothing suits the engine or the zip isn't shipped. Call off the UI thread.
pub fn install(dest_root: &Path, engine_major: u32) -> io::Result<Option<PathBuf>> {
    // One at a time: two profiles, or a setting turned off and on, may ask together, and would unpack over each other.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(c) = bundled(dest_root, engine_major) else { return Ok(None) };
    let exe = std::env::current_exe()?;
    unpack(c, &exe.with_file_name("extensions").join(c.file), dest_root)
}

fn unpack(c: &Choice, zip: &Path, dest_root: &Path) -> io::Result<Option<PathBuf>> {
    let dest = dest_root.join(c.dir_name);
    let mark = dest_root.join(format!("{}.sha256", c.dir_name));
    let there = dest.join("manifest.json").is_file();
    if there && std::fs::read_to_string(&mark).is_ok_and(|m| m == c.sha256) { return Ok(Some(dest)); }
    let bytes = match std::fs::read(zip) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(there.then_some(dest)),
        Err(e) => return Err(e),
    };
    let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    if sum != c.sha256 { return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} is not the file this version ships with", c.file))); }
    let tmp = dest_root.join(format!("{}.new", c.dir_name));
    if tmp.exists() { std::fs::remove_dir_all(&tmp)?; }
    std::fs::create_dir_all(&tmp)?;
    let done = extract(&bytes, &tmp).and_then(|_| {
        // Gone first, so a crash from here on means unpacking again.
        if mark.exists() { std::fs::remove_file(&mark)?; }
        if dest.exists() { std::fs::remove_dir_all(&dest)?; }
        std::fs::rename(&tmp, &dest)?;
        std::fs::write(&mark, c.sha256)
    });
    if done.is_err() { let _ = std::fs::remove_dir_all(&tmp); }
    done.map(|_| Some(dest))
}

/// Unpacks the folder that holds manifest.json.
fn extract(bytes: &[u8], into: &Path) -> io::Result<()> {
    let mut z = zip::ZipArchive::new(io::Cursor::new(bytes)).map_err(io::Error::other)?;
    let root = z.file_names().filter(|n| n.ends_with("manifest.json")).min_by_key(|n| n.len())
        .and_then(|n| n.strip_suffix("manifest.json")).ok_or(io::ErrorKind::InvalidData)?.to_string();
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(io::Error::other)?;
        let Some(path) = f.enclosed_name() else { return Err(io::ErrorKind::InvalidData.into()) };
        let Ok(path) = path.strip_prefix(&root) else { continue };
        let path = into.join(path);
        if f.is_dir() { std::fs::create_dir_all(&path)?; continue; }
        if let Some(up) = path.parent() { std::fs::create_dir_all(up)?; }
        let mut data = Vec::with_capacity(f.size() as usize);
        f.read_to_end(&mut data)?;
        std::fs::write(&path, data)?;
    }
    Ok(())
}

/// Switches that let the original load. Several `--enable-features` don't add
/// up in Chromium, so these must go through `web::arguments`' joining.
/// Names an engine doesn't know are ignored.
pub fn arguments() -> Vec<String> {
    if !b(K::SHIELD) || !b(K::EXTENSIONS) || is(K::BLOCKER, "builtin") { return vec![]; }
    vec![
        "--enable-features=AllowLegacyMV2Extensions,msEdgeAllowLegacyMV2Extensions".into(),
        "--disable-features=ExtensionManifestV2Unsupported,ExtensionManifestV2Disabled,ExtensionManifestV2DeprecationWarning,\
            msEdgeExtensionManifestV2Unsupported,msEdgeExtensionManifestV2Disabled,msEdgeExtensionManifestV2DeprecationWarning".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rusearch-ubo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn picks_by_engine() {
        let d = dir("pick");
        let pick = |m| bundled(&d, m).map(|c| c.dir_name);
        assert_eq!([109, 119, 127, 150, 151, 154, 155, 159].map(pick), [None, Some("ublock"), Some("ublock"), Some("ublock"), Some("ublock-lite"), Some("ublock-lite"), Some("ublock"), Some("ublock")]);
        refused(&d, 159).unwrap();
        assert_eq!([159, 160].map(pick), [Some("ublock-lite"), Some("ublock")]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// RUSEARCH_EXTENSIONS is the folder tools/fetch-ublock fills.
    #[test]
    fn unpacks_the_shipped_files() {
        let Some(zips) = std::env::var_os("RUSEARCH_EXTENSIONS").map(PathBuf::from) else { return };
        let d = dir("unpack");
        for c in [&ORIGINAL, &LITE] {
            let to = unpack(c, &zips.join(c.file), &d).unwrap().unwrap();
            let m: serde_json::Value = serde_json::from_slice(&std::fs::read(to.join("manifest.json")).unwrap()).unwrap();
            assert_eq!(m["version"], c.version);
            assert!(to.join("LICENSE.txt").is_file());
            // Again without the zip: nothing to do.
            assert_eq!(unpack(c, Path::new("none"), &d).unwrap().unwrap(), to);
            // A half-done unpacking is done over.
            std::fs::remove_file(d.join(format!("{}.sha256", c.dir_name))).unwrap();
            std::fs::write(to.join("stray"), "x").unwrap();
            unpack(c, &zips.join(c.file), &d).unwrap();
            assert!(!to.join("stray").exists());
        }
        let bad = d.join("bad.zip");
        std::fs::write(&bad, "PK").unwrap();
        std::fs::remove_file(d.join("ublock.sha256")).unwrap();
        assert!(unpack(&ORIGINAL, &bad, &d).is_err());
        assert!(d.join("ublock/manifest.json").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
