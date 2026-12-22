//! Secure DNS: Chromium itself looks names up through the chosen
//! DNS-over-HTTPS service.
//!
//! WebView2 has no API for it, so this writes the preference Chromium's own
//! settings page would, into `EBWebView\Local State`, before Chromium starts.
//! On a PC managed by an organisation Chromium ignores it.

use crate::settings::{b, is, s, K};
use serde_json::{json, Map, Value};
use std::io;
use std::path::Path;

/// The service's address, or None for Windows' own or a setting that can't be used.
pub fn template() -> Option<String> {
    Some(match &*s(K::DNS) {
        "adguard" => "https://dns.adguard-dns.com/dns-query".into(),
        "nextdns" => {
            let id = s(K::DNS_NEXT);
            if id.is_empty() || id.len() > 32 || !id.bytes().all(|c| c.is_ascii_alphanumeric()) { return None; }
            format!("https://dns.nextdns.io/{id}")
        }
        "quad9" => "https://dns.quad9.net/dns-query".into(),
        "cloudflare" => "https://security.cloudflare-dns.com/dns-query".into(),
        "mullvad" => "https://base.dns.mullvad.net/dns-query".into(),
        "custom" => return custom(&s(K::DNS_URL)),
        _ => return None,
    })
}

fn custom(url: &str) -> Option<String> {
    let rest = url.get(..8).filter(|p| p.eq_ignore_ascii_case("https://")).and(url.get(8..))?;
    let host = rest.split(['/', '?', '#', '{']).next()?;
    // Chromium takes a list separated by spaces; one service was asked for.
    let fine = !host.is_empty() && !host.starts_with(':') && !host.contains('@') && url.len() < 2048
        && url.bytes().all(|c| c.is_ascii_graphic() && !matches!(c, b'"' | b'\\' | b'<' | b'>' | b'#'));
    fine.then(|| format!("https://{rest}"))
}

/// Something to tell the user: a service was chosen, but lookups would go unprotected.
pub fn problem() -> Option<&'static str> {
    if template().is_some() { return None; }
    match &*s(K::DNS) {
        "nextdns" => Some("Secure DNS is off: enter your NextDNS configuration ID"),
        "custom" => Some("Secure DNS is off: its address must start with https://"),
        _ => None,
    }
}

fn mode() -> &'static str {
    // These refuse a name by saying it doesn't exist, and in "automatic"
    // Chromium answers a failed lookup by asking Windows, which undoes the block.
    if b(K::DNS_STRICT) || is(K::DNS, "quad9") || is(K::DNS, "mullvad") { "secure" } else { "automatic" }
}

/// Call before Chromium starts: a running one overwrites the file when it quits.
/// `data_dir` is the user data folder WebView2 is given.
pub fn prepare(data_dir: &Path) -> io::Result<()> {
    let dir = data_dir.join("EBWebView");
    let file = dir.join("Local State");
    let old = match std::fs::read(&file) {
        Ok(old) => Some(old),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let want = template().map(|t| json!({ "mode": mode(), "templates": t }));
    let Some(new) = merge(old.as_deref(), want.as_ref())? else { return Ok(()) };
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join("Local State.rusearch");
    std::fs::write(&tmp, new)?;
    std::fs::rename(&tmp, &file).inspect_err(|_| { let _ = std::fs::remove_file(&tmp); })
}

/// The file's new contents, or None when it is right already. A file that
/// can't be read is left alone: it holds the key to saved passwords and cookies.
fn merge(old: Option<&[u8]>, want: Option<&Value>) -> io::Result<Option<Vec<u8>>> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "Local State is damaged");
    let mut all: Map<String, Value> = match old {
        Some(b) => serde_json::from_slice(b).map_err(|_| bad())?,
        None => Map::new(),
    };
    let before = all.get("dns_over_https").cloned();
    let mut ours = before.as_ref().and_then(Value::as_object).cloned().unwrap_or_default();
    ours.remove("mode");
    ours.remove("templates");
    if let Some(Value::Object(w)) = want { ours.extend(w.clone()); }
    let after = (!ours.is_empty()).then_some(Value::Object(ours));
    if before == after { return Ok(None); }
    match after {
        Some(v) => { all.insert("dns_over_https".into(), v); }
        None => { all.remove("dns_over_https"); }
    }
    serde_json::to_vec(&all).map(Some).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::set;

    #[test]
    fn templates() {
        assert_eq!(template().unwrap(), "https://dns.adguard-dns.com/dns-query");
        set(K::DNS, &json!("nextdns")).unwrap();
        assert!(template().is_none() && problem().is_some());
        for bad in ["ab/../c", "a b", "é", "abc?x", "abc123/dev"] { set(K::DNS_NEXT, &json!(bad)).unwrap(); assert!(template().is_none(), "{bad}"); }
        set(K::DNS_NEXT, &json!(" abc123 ")).unwrap();
        assert_eq!(template().unwrap(), "https://dns.nextdns.io/abc123");
        assert_eq!((problem(), mode()), (None, "automatic"));
        set(K::DNS, &json!("quad9")).unwrap();
        assert_eq!(mode(), "secure");
        set(K::DNS, &json!("system")).unwrap();
        assert!(template().is_none() && problem().is_none());
        for bad in ["", "http://x/dns", "https://", "https:///q", "https://a b/", "https://u@x/", "https://x/\"", "ééééé", "https://x/ https://y/"] { assert!(custom(bad).is_none(), "{bad}"); }
        assert_eq!(custom("HTTPS://dns.example/q{?dns}").unwrap(), "https://dns.example/q{?dns}");
    }

    #[test]
    fn merges_and_undoes() {
        let dir = std::env::temp_dir().join(format!("rusearch-dns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("EBWebView").join("Local State");
        let read = || serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap();
        set(K::DNS, &json!("system")).unwrap();
        prepare(&dir).unwrap();
        assert!(!file.exists());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let start = json!({"os_crypt": {"encrypted_key": "RFBBUEk="}, "t": "13380000000000000", "n": 1.5, "dns_over_https": {"automatic_mode_fallback_to_doh": true}});
        std::fs::write(&file, start.to_string()).unwrap();
        set(K::DNS, &json!("adguard")).unwrap();
        prepare(&dir).unwrap();
        let v = read();
        assert_eq!(v["dns_over_https"], json!({"mode": "automatic", "templates": "https://dns.adguard-dns.com/dns-query", "automatic_mode_fallback_to_doh": true}));
        assert_eq!(v["os_crypt"], start["os_crypt"]);
        assert!(merge(Some(v.to_string().as_bytes()), Some(&json!({"mode": "automatic", "templates": template()}))).unwrap().is_none());
        set(K::DNS, &json!("system")).unwrap();
        prepare(&dir).unwrap();
        assert_eq!(read(), start);
        std::fs::write(&file, "{torn").unwrap();
        set(K::DNS, &json!("adguard")).unwrap();
        assert!(prepare(&dir).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{torn");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
