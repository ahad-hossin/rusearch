//! The files in the profile folder, written behind the UI's back by one thread.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const PAUSE: Duration = Duration::from_millis(300);

/// What is owed to one file.
enum Owed { Whole(Vec<u8>), More(Vec<u8>), Gone }

#[derive(Default)]
struct Queue { owed: HashMap<String, Owed>, due: Option<Instant>, busy: bool, writing: Vec<String>, rounds: u64,
    /// There, and not to be opened: what we took to be empty is never saved over them.
    held: Vec<String> }

static DIR: OnceLock<PathBuf> = OnceLock::new();
static QUEUE: OnceLock<Mutex<Queue>> = OnceLock::new();
static WAKE: Condvar = Condvar::new();
static DONE: Condvar = Condvar::new();

fn queue() -> MutexGuard<'static, Queue> {
    QUEUE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Call once, first. Later calls change nothing.
pub fn init(dir: PathBuf) {
    if DIR.set(dir).is_err() { return; }
    let _ = fs::create_dir_all(self::dir());
    let _ = std::thread::Builder::new().name("store".into()).stack_size(128 * 1024).spawn(work);
}

pub fn dir() -> &'static Path { DIR.get().map_or(Path::new("."), |d| d) }

/// A file as it stands, queued changes included. One that isn't there and one that can't be read are both None,
/// but `write` leaves the second alone from then on.
pub fn read(name: &str) -> Option<Vec<u8>> { look(name).unwrap_or_else(|_| { queue().held.push(name.to_string()); None }) }
/// The same, telling a file that isn't there, which is `Ok(None)`, from one that can't be read: that one must not be written over.
pub fn look(name: &str) -> io::Result<Option<Vec<u8>>> {
    // Only this file's own changes are worth waiting for.
    let waiting = {
        let q = queue();
        match q.owed.get(name) {
            Some(Owed::Whole(b)) => return Ok(Some(b.clone())),
            Some(Owed::Gone) => return Ok(None),
            Some(Owed::More(_)) => true,
            None => q.writing.iter().any(|w| w == name),
        }
    };
    if waiting { flush(); }
    let path = dir().join(name);
    // Another program may hold it for a moment. One that keeps holding it is not an empty file.
    let mut tries = 0;
    loop {
        match fs::read(&path) {
            Ok(b) => return Ok(Some(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) if tries < 5 => { tries += 1; std::thread::sleep(Duration::from_millis(40)); }
            Err(e) => return Err(e),
        }
    }
}

pub fn write(name: &str, bytes: Vec<u8>) {
    if queue().held.iter().any(|h| h == name) { return; }
    change(name, |_| Owed::Whole(bytes))
}

pub fn append(name: &str, bytes: Vec<u8>) {
    change(name, |old| match old {
        None => Owed::More(bytes),
        Some(Owed::Gone) => Owed::Whole(bytes),
        Some(Owed::Whole(mut b)) => { b.extend(bytes); Owed::Whole(b) }
        Some(Owed::More(mut b)) => { b.extend(bytes); Owed::More(b) }
    })
}

pub fn remove(name: &str) { change(name, |_| Owed::Gone) }

fn change(name: &str, f: impl FnOnce(Option<Owed>) -> Owed) {
    let mut q = queue();
    let old = q.owed.remove(name);
    q.owed.insert(name.to_string(), f(old));
    if q.due.is_none() { q.due = Some(Instant::now() + PAUSE); WAKE.notify_one(); }
}

/// Blocks until everything is on disk, or has failed a few times over.
pub fn flush() {
    let mut q = queue();
    let start = q.rounds;
    while (q.busy || !q.owed.is_empty()) && q.rounds < start + 3 {
        if !q.owed.is_empty() { q.due = Some(Instant::now()); WAKE.notify_one(); }
        q = DONE.wait_timeout(q, Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner()).0;
        // No thread to do it: do it here.
        if DIR.get().is_none() { return; }
    }
}

fn work() {
    let mut q = queue();
    loop {
        q = match q.due {
            None => WAKE.wait(q).unwrap_or_else(|e| e.into_inner()),
            Some(at) => {
                let now = Instant::now();
                if at > now { WAKE.wait_timeout(q, at - now).unwrap_or_else(|e| e.into_inner()).0 } else {
                    let jobs = std::mem::take(&mut q.owed);
                    q.due = None;
                    q.busy = true;
                    q.writing = jobs.keys().cloned().collect();
                    drop(q);
                    let mut left = vec![];
                    for (name, job) in jobs { if perform(&name, &job).is_err() { left.push((name, job)); } }
                    q = queue();
                    q.busy = false;
                    q.writing = vec![];
                    q.rounds += 1;
                    for (name, job) in left {
                        let newer = q.owed.remove(&name);
                        let owed = match (job, newer) {
                            (job, None) => job,
                            (Owed::Whole(mut a) , Some(Owed::More(b))) => { a.extend(b); Owed::Whole(a) }
                            (Owed::More(mut a), Some(Owed::More(b))) => { a.extend(b); Owed::More(a) }
                            (Owed::Gone, Some(Owed::More(b))) => Owed::Whole(b),
                            (_, Some(newer)) => newer,
                        };
                        q.owed.insert(name, owed);
                        q.due = Some(Instant::now() + Duration::from_secs(3));
                    }
                    DONE.notify_all();
                    q
                }
            }
        };
    }
}

fn perform(name: &str, job: &Owed) -> io::Result<()> {
    let path = dir().join(name);
    // Virus scanners and backup tools hold a file for a moment.
    let mut tries = 0;
    loop {
        match once(&path, job) {
            Err(_) if tries < 4 => { tries += 1; std::thread::sleep(Duration::from_millis(15 << tries)); }
            r => return r,
        }
    }
}

fn once(path: &Path, job: &Owed) -> io::Result<()> {
    match job {
        Owed::Gone => match fs::remove_file(path) { Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e), _ => Ok(()) },
        Owed::Whole(bytes) => {
            if let Some(p) = path.parent() { fs::create_dir_all(p)?; }
            let mut tmp = path.as_os_str().to_owned();
            tmp.push(".tmp");
            let mut f = fs::File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, path)
        }
        Owed::More(bytes) => {
            if let Some(p) = path.parent() { fs::create_dir_all(p)?; }
            let mut f = fs::OpenOptions::new().append(true).create(true).open(path)?;
            let len = f.metadata()?.len();
            f.write_all(bytes).inspect_err(|_| {
                // A half-written line would be written again on the next try.
                if let Ok(f) = fs::OpenOptions::new().write(true).open(path) { let _ = f.set_len(len); }
            })
        }
    }
}

/// A file of the running test's own: they run side by side.
/// With RUSEARCH_TRACE set to a file, notes there what happens and when. For finding faults: it is off otherwise.
pub fn trace(what: std::fmt::Arguments) {
    static TO: OnceLock<Option<(Mutex<fs::File>, Instant)>> = OnceLock::new();
    let to = TO.get_or_init(|| Some((Mutex::new(fs::OpenOptions::new().create(true).append(true).open(std::env::var_os("RUSEARCH_TRACE")?).ok()?), Instant::now())));
    if let Some((f, start)) = to { if let Ok(mut f) = f.lock() { let _ = writeln!(f, "{:>7} {what}", start.elapsed().as_millis()); } }
}
#[macro_export]
macro_rules! trace { ($($x:tt)*) => { $crate::store::trace(format_args!($($x)*)) } }

#[cfg(test)]
pub fn test_name(file: &str) -> String { format!("{file}.{:?}", std::thread::current().id()) }

#[cfg(test)]
pub fn test_init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let d = std::env::temp_dir().join(format!("rusearch-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        init(d);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_cannot_be_read_is_not_written() {
        test_init();
        let p = dir().join("held.json");
        // A folder in its place stands in for a file another program holds.
        fs::create_dir_all(&p).unwrap();
        assert!(read("held.json").is_none());
        fs::remove_dir(&p).unwrap();
        write("held.json", b"{}".to_vec());
        write("free.json", b"{}".to_vec());
        flush();
        assert!(!p.exists() && dir().join("free.json").exists());
    }
    #[test]
    fn writes_are_seen_at_once_and_land_in_order() {
        test_init();
        assert_eq!(read("none"), None);
        write("a", b"1".to_vec());
        write("a", b"2".to_vec());
        assert_eq!(read("a").unwrap(), b"2");
        append("a", b"3".to_vec());
        append("a", b"4".to_vec());
        assert_eq!(read("a").unwrap(), b"234");
        remove("a");
        append("a", b"5".to_vec());
        assert_eq!(read("a").unwrap(), b"5");
        append("a", b"6".to_vec());
        write("a", b"7".to_vec());
        append("a", b"8".to_vec());
        assert_eq!(read("a").unwrap(), b"78");
        write("sub/dir/x", b"y".to_vec());
        flush();
        assert_eq!(fs::read(dir().join("sub/dir/x")).unwrap(), b"y");
        assert!(!dir().join("a.tmp").exists());
        remove("a");
        assert_eq!(read("a"), None);
        remove("a");
        flush();
    }
    #[test]
    fn a_file_that_cannot_be_read_is_not_one_that_is_not_there() {
        test_init();
        assert!(matches!(look("nowhere"), Ok(None)));
        fs::create_dir_all(dir().join("unreadable")).unwrap();
        assert!(look("unreadable").is_err());
        assert_eq!(read("unreadable"), None);
    }
    #[test]
    fn lands_by_itself() {
        test_init();
        write("later", b"x".to_vec());
        for _ in 0..100 { if dir().join("later").exists() { return; } std::thread::sleep(Duration::from_millis(30)); }
        panic!("never written");
    }
    #[test]
    fn a_file_that_cannot_be_written_does_not_hang_or_lose_later_ones() {
        test_init();
        fs::create_dir_all(dir().join("blocked/x")).unwrap();
        write("blocked", b"1".to_vec());
        write("fine", b"2".to_vec());
        flush();
        assert_eq!(fs::read(dir().join("fine")).unwrap(), b"2");
        fs::remove_dir_all(dir().join("blocked")).unwrap();
        flush();
        assert_eq!(fs::read(dir().join("blocked")).unwrap(), b"1");
    }
    #[test]
    fn many_threads() {
        test_init();
        std::thread::scope(|s| for t in 0..4 {
            s.spawn(move || for i in 0..200 { append("many", format!("{t} {i}\n").into_bytes()); if i % 50 == 0 { flush(); } });
        });
        let text = String::from_utf8(read("many").unwrap()).unwrap();
        assert_eq!(text.lines().count(), 800);
        for t in 0..4 { assert!(text.lines().filter_map(|l| l.strip_prefix(&format!("{t} "))).map(|n| n.parse::<i32>().unwrap()).is_sorted()); }
    }
}
