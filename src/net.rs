//! Small downloads through WinHTTP: suggestions, filter lists, extensions.
//! No cookies, no credentials, https only except to this PC itself.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::*;
use windows_core::{w, HSTRING, PCWSTR};

struct Handle(*mut c_void);
// WinHTTP handles may be used and closed from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) { unsafe { let _ = WinHttpCloseHandle(self.0); } }
}
impl Handle {
    fn new(h: *mut c_void) -> Result<Handle, String> {
        if h.is_null() { Err(reason(unsafe { GetLastError() }.0)) } else { Ok(Handle(h)) }
    }
    fn set(&self, option: u32, value: u32) -> bool {
        unsafe { WinHttpSetOption(Some(self.0), option, Some(&value.to_ne_bytes())).is_ok() }
    }
}

struct Shared { proxy: String, session: Option<Arc<Handle>> }
// One session for everything keeps connections alive between suggestions.
static SHARED: Mutex<Shared> = Mutex::new(Shared { proxy: String::new(), session: None });

/// Follows the browser's own proxy setting (K::PROXY); empty is Windows' own.
/// WinHTTP has no SOCKS, so with a SOCKS proxy requests fail rather than go around it.
pub fn set_proxy(proxy: &str) {
    let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if s.proxy != proxy.trim() {
        s.proxy = proxy.trim().to_string();
        s.session = None;
    }
}

fn session() -> Result<Arc<Handle>, String> {
    let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(h) = &s.session { return Ok(h.clone()); }
    let lower = s.proxy.to_ascii_lowercase();
    if lower.starts_with("socks") { return Err("This download can't go through a SOCKS proxy".into()); }
    let agent = w!("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Rusearch");
    let raw = unsafe {
        if lower.is_empty() || lower == "direct://" {
            let kind = if lower.is_empty() { WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY } else { WINHTTP_ACCESS_TYPE_NO_PROXY };
            WinHttpOpen(agent, kind, PCWSTR::null(), PCWSTR::null(), 0)
        } else {
            let name = HSTRING::from(s.proxy.trim_end_matches('/'));
            WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_NAMED_PROXY, &name, w!("<local>"), 0)
        }
    };
    let h = Handle::new(raw)?;
    let tls12 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
    if !h.set(WINHTTP_OPTION_SECURE_PROTOCOLS, tls12 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3) {
        h.set(WINHTTP_OPTION_SECURE_PROTOCOLS, tls12);
    }
    let h = Arc::new(h);
    s.session = Some(h.clone());
    Ok(h)
}

fn reason(code: u32) -> String {
    match code {
        12002 => "The server took too long to answer".into(),
        12007 => "The server couldn't be found".into(),
        12029 | 12030 | 12152 => "The server couldn't be reached".into(),
        12037 | 12038 | 12044 | 12045 | 12157 | 12169 | 12170 | 12175 | 12179 => "The connection isn't secure".into(),
        12156 => "The server sends round in circles".into(),
        12005 | 12006 => "That isn't a web address".into(),
        n => format!("The download failed ({n})"),
    }
}
fn failed(e: windows_core::Error) -> String { reason((e.code().0 & 0xffff) as u32) }

fn loopback(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    h == "localhost" || h.ends_with(".localhost") || h.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

struct Target { https: bool, host: String, port: u16, path: String }

fn crack(url: &str) -> Result<Target, String> {
    let wide: Vec<u16> = url.split('#').next().unwrap_or("").encode_utf16().collect();
    if wide.is_empty() || wide.contains(&0) { return Err(reason(12005)); }
    let mut c = URL_COMPONENTS {
        dwStructSize: size_of::<URL_COMPONENTS>() as u32,
        dwHostNameLength: u32::MAX, dwUserNameLength: u32::MAX, dwUrlPathLength: u32::MAX, dwExtraInfoLength: u32::MAX,
        ..Default::default()
    };
    unsafe { WinHttpCrackUrl(&wide, 0, &mut c) }.map_err(|_| reason(12005))?;
    let part = |p: windows_core::PWSTR, n: u32| if p.is_null() { String::new() } else {
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p.0, n as usize) })
    };
    let https = c.nScheme == WINHTTP_INTERNET_SCHEME_HTTPS;
    let host = part(c.lpszHostName, c.dwHostNameLength);
    if host.is_empty() || c.dwUserNameLength > 0 { return Err(reason(12005)); }
    if !https && !loopback(&host) { return Err("Only https addresses are downloaded".into()); }
    let mut path = part(c.lpszUrlPath, c.dwUrlPathLength) + &part(c.lpszExtraInfo, c.dwExtraInfoLength);
    if !path.starts_with('/') { path.insert(0, '/'); }
    Ok(Target { https, host, port: c.nPort, path })
}

/// Blocks until the whole body is here. An answer that isn't 2xx is an error,
/// as is one past `max_bytes` (counted after decompression) or `timeout_ms` in all.
pub fn get(url: &str, max_bytes: usize, timeout_ms: u32) -> Result<Vec<u8>, String> {
    let t = crack(url)?;
    let session = session()?;
    let until = Instant::now() + Duration::from_millis(timeout_ms as u64);
    let left = || until.saturating_duration_since(Instant::now()).as_millis().min(i32::MAX as u128) as i32;
    unsafe {
        let connect = Handle::new(WinHttpConnect(session.0, &HSTRING::from(&t.host), t.port, 0))?;
        let flags = if t.https { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let req = Handle::new(WinHttpOpenRequest(connect.0, w!("GET"), &HSTRING::from(&t.path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags))?;
        // Zero would mean "for ever".
        let ms = timeout_ms.clamp(1, i32::MAX as u32) as i32;
        WinHttpSetTimeouts(req.0, ms, ms, ms, ms).map_err(failed)?;
        req.set(WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, ms as u32);
        // Without these two it could send what this PC knows, so they must hold.
        if !req.set(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION)
            || !req.set(WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP) {
            return Err(reason(GetLastError().0));
        }
        req.set(WINHTTP_OPTION_DECOMPRESSION, WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE);
        WinHttpSendRequest(req.0, None, None, 0, 0, 0).map_err(failed)?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(failed)?;

        // A redirect from this PC may have led to plain http elsewhere.
        let mut wide = vec![0u16; 4096];
        let mut n = (wide.len() * 2) as u32;
        WinHttpQueryOption(req.0, WINHTTP_OPTION_URL, Some(wide.as_mut_ptr().cast()), &mut n).map_err(failed)?;
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        crack(&String::from_utf16_lossy(&wide[..end]))?;

        let mut status = 0u32;
        let mut n = 4u32;
        WinHttpQueryHeaders(req.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(),
            Some((&mut status as *mut u32).cast()), &mut n, std::ptr::null_mut()).map_err(failed)?;
        if !(200..300).contains(&status) { return Err(format!("The server answered {status}")); }

        let mut out: Vec<u8> = Vec::new();
        let mut have = 0;
        loop {
            let ms = left();
            if ms <= 0 { return Err(reason(12002)); }
            req.set(WINHTTP_OPTION_RECEIVE_TIMEOUT, ms as u32);
            if out.len() - have < 16 << 10 {
                let grow = have.clamp(16 << 10, 1 << 20);
                out.resize(have + grow, 0);
            }
            let mut got = 0u32;
            WinHttpReadData(req.0, out[have..].as_mut_ptr().cast(), (out.len() - have) as u32, &mut got).map_err(failed)?;
            if got == 0 { break; }
            have += got as usize;
            if have > max_bytes { return Err("The file is too big".into()); }
        }
        out.truncate(have);
        Ok(out)
    }
}

/// `get` on a thread of its own; `then` runs on that thread, whatever happens.
pub fn get_async(url: impl Into<String>, max_bytes: usize, timeout_ms: u32, then: impl FnOnce(Result<Vec<u8>, String>) + Send + 'static) {
    let job = Arc::new(Mutex::new(Some(then)));
    let theirs = job.clone();
    let url = url.into();
    let take = |j: &Mutex<Option<_>>| j.lock().unwrap_or_else(|e| e.into_inner()).take();
    let started = std::thread::Builder::new().name("net".into()).stack_size(256 << 10).spawn(move || {
        let got = get(&url, max_bytes, timeout_ms);
        if let Some(f) = take(&theirs) { f(got) }
    });
    if started.is_err() {
        if let Some(f) = take(&job) { f(Err("Windows has no room for another thread".into())) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn serve(answers: Vec<&'static str>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        (port, std::thread::spawn(move || answers.into_iter().map(|a| {
            let (mut c, _) = l.accept().unwrap();
            let mut b = [0; 4096];
            let n = c.read(&mut b).unwrap();
            c.write_all(a.replace("PORT", &port.to_string()).as_bytes()).unwrap();
            String::from_utf8_lossy(&b[..n]).into_owned()
        }).collect()))
    }

    #[test]
    fn follows_redirects_without_cookies() {
        let (port, h) = serve(vec![
            "HTTP/1.1 302 Found\r\nSet-Cookie: a=b\r\nLocation: /two?q=1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
        ]);
        assert_eq!(get(&format!("http://127.0.0.1:{port}/one#x"), 100, 5000).unwrap(), b"hello");
        let asked = h.join().unwrap();
        assert!(asked[0].starts_with("GET /one HTTP"), "{}", asked[0]);
        assert!(asked[1].starts_with("GET /two?q=1 "));
        assert!(!asked[1].to_lowercase().contains("cookie"));
    }
    #[test]
    fn refuses() {
        for u in ["http://example.com/", "ftp://127.0.0.1/", "file:///c:/x", "", "nonsense", "https://me:pw@example.com/", "http://127.0.0.1.example.com/"] {
            assert!(get(u, 10, 1000).is_err(), "{u}");
        }
        let (port, _h) = serve(vec!["HTTP/1.1 200 OK\r\nContent-Length: 50\r\nConnection: close\r\n\r\n01234567890123456789012345678901234567890123456789"]);
        assert_eq!(get(&format!("http://127.0.0.1:{port}/"), 20, 5000).unwrap_err(), "The file is too big");
        let (port, _h) = serve(vec!["HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"]);
        assert_eq!(get(&format!("http://localhost:{port}/"), 20, 5000).unwrap_err(), "The server answered 404");
    }
    #[test]
    fn times_out() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let t = Instant::now();
        assert!(get(&format!("http://{}/", l.local_addr().unwrap()), 20, 700).is_err());
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    }
    #[test]
    fn async_answers() {
        let (tx, rx) = std::sync::mpsc::channel();
        get_async("http://example.com", 1, 1000, move |r| tx.send(r).unwrap());
        assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().is_err());
    }
}
