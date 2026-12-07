//! mbrowser's own downloader (Windows): WebView2's downloads could stop at 100% and never finish (a runtime
//! fault, WebView2Feedback #5638), so http(s) downloads are cancelled in WebView2 and fetched here with the
//! page's cookies, user agent and referrer. The file is written as `<name>.part` and renamed when complete,
//! like Chrome / Firefox; pause keeps the .part and resume continues it with a Range request.

use super::*;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicI64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Spec {
    pub url: String,
    pub cookie: String,
    pub ua: String,
    pub referer: String,
    pub proxy: Option<String>,
}

#[derive(Clone, Default)]
struct Job {
    cmd: Arc<AtomicU8>, // 0 run, 1 pause, 2 cancel
    got: Arc<AtomicI64>,
    total: Arc<AtomicI64>,
    end: Arc<Mutex<Option<String>>>,
}

thread_local! {
    static PROXY: RefCell<Option<EventLoopProxy<Ev>>> = const { RefCell::new(None) };
    static JOBS: RefCell<std::collections::HashMap<String, (Spec, Job)>> = RefCell::new(Default::default());
}

pub fn part_path(path: &std::path::Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

/// Start (or, with `resume`, continue) the download of `spec.url` into `path`.
pub fn begin(spec: Spec, path: PathBuf, p: &EventLoopProxy<Ev>, resume: bool) {
    let key = path.to_string_lossy().to_string();
    let job = Job::default();
    PROXY.with(|x| *x.borrow_mut() = Some(p.clone()));
    if !resume {
        let _ = std::fs::remove_file(part_path(&path));
        let _ = p.send_event(Ev::DlStart { url: spec.url.clone(), path: path.clone() });
        dl::log(&format!("download (own) start {} -> {key}", spec.url));
    } else {
        dl::log(&format!("download (own) resume {key}"));
    }
    JOBS.with(|m| m.borrow_mut().insert(key.clone(), (spec.clone(), job.clone())));
    let j2 = job.clone();
    let path2 = path.clone();
    std::thread::spawn(move || {
        let r = run(&spec, &path2, &j2);
        *j2.end.lock().unwrap() = Some(r);
    });
    let p2 = p.clone();
    glib::timeout_add_local(Duration::from_millis(250), move || {
        let (got, total) = (job.got.load(Ordering::Relaxed), job.total.load(Ordering::Relaxed));
        let end = job.end.lock().unwrap().clone();
        match end {
            None => {
                let _ = p2.send_event(Ev::DlProgress { path: key.clone(), received: got, total, state: "progressing".into() });
                glib::ControlFlow::Continue
            }
            Some(st) => {
                dl::log(&format!("download (own) {st} {got}/{total} {key}"));
                if st != "paused" {
                    JOBS.with(|m| m.borrow_mut().remove(&key));
                }
                let total = if st == "completed" { total.max(got) } else { total };
                let _ = p2.send_event(Ev::DlProgress { path: key.clone(), received: got, total, state: st });
                glib::ControlFlow::Break
            }
        }
    });
}

/// pause / resume / cancel; false when this download is not ours
pub fn action(path: &str, what: &str) -> bool {
    let Some(p) = PROXY.with(|x| x.borrow().clone()) else { return false };
    let p = &p;
    let Some((spec, job)) = JOBS.with(|m| m.borrow().get(path).cloned()) else { return false };
    let paused = job.end.lock().unwrap().as_deref() == Some("paused");
    match what {
        "pause" if !paused => job.cmd.store(1, Ordering::Relaxed),
        "resume" if paused => begin(spec, PathBuf::from(path), p, true),
        "cancel" if paused => {
            JOBS.with(|m| m.borrow_mut().remove(path));
            let _ = std::fs::remove_file(part_path(std::path::Path::new(path)));
            let _ = p.send_event(Ev::DlProgress { path: path.to_string(), received: job.got.load(Ordering::Relaxed), total: job.total.load(Ordering::Relaxed), state: "cancelled".into() });
        }
        "cancel" => job.cmd.store(2, Ordering::Relaxed),
        _ => {}
    }
    true
}

fn host_of(url: &str) -> String {
    url.split("://").nth(1).unwrap_or("").split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("").split(':').next().unwrap_or("").to_lowercase()
}

fn join_url(base: &str, loc: &str) -> String {
    if loc.contains("://") {
        return loc.to_string();
    }
    let scheme = base.split("://").next().unwrap_or("https");
    if let Some(rest) = loc.strip_prefix("//") {
        return format!("{scheme}://{rest}");
    }
    let after = base.split("://").nth(1).unwrap_or("");
    let origin_end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let origin = format!("{scheme}://{}", &after[..origin_end]);
    if loc.starts_with('/') {
        return format!("{origin}{loc}");
    }
    let path = &after[origin_end..];
    let path = path.split(['?', '#']).next().unwrap_or("");
    let dir = path.rfind('/').map(|i| &path[..=i]).unwrap_or("/");
    format!("{origin}{dir}{loc}")
}

fn run(spec: &Spec, path: &std::path::Path, job: &Job) -> String {
    let part = part_path(path);
    let mut fails = 0u32;
    loop {
        match attempt(spec, path, &part, job) {
            Ok(st) => return st,
            Err(e) => {
                fails += 1;
                dl::log(&format!("download (own) error ({fails}): {e} {}", path.display()));
                if fails > 5 || job.cmd.load(Ordering::Relaxed) != 0 {
                    return format!("interrupted:{e}");
                }
                std::thread::sleep(Duration::from_secs(2 * fails as u64));
            }
        }
    }
}

/// One request (following redirects); Err = worth trying again from where it stopped.
fn attempt(spec: &Spec, path: &std::path::Path, part: &std::path::Path, job: &Job) -> Result<String, String> {
    let mut ab = ureq::AgentBuilder::new().redirects(0).timeout_connect(Duration::from_secs(20)).timeout_read(Duration::from_secs(60));
    if let Some(px) = &spec.proxy {
        if let Ok(px) = ureq::Proxy::new(px) {
            ab = ab.proxy(px);
        }
    }
    let agent = ab.build();
    let start = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    let first_host = host_of(&spec.url);
    let mut url = spec.url.clone();
    let mut hops = 0;
    let resp = loop {
        let mut req = agent.get(&url);
        if !spec.ua.is_empty() {
            req = req.set("User-Agent", &spec.ua);
        }
        if !spec.referer.is_empty() && spec.referer.starts_with("http") {
            req = req.set("Referer", &spec.referer);
        }
        // the page's cookies only go to the host they came from
        if !spec.cookie.is_empty() && host_of(&url) == first_host {
            req = req.set("Cookie", &spec.cookie);
        }
        if start > 0 {
            req = req.set("Range", &format!("bytes={start}-"));
        }
        let r = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(416, _)) if start > 0 => {
                // the .part already holds everything
                return finish(path, part, job, &spec.url);
            }
            Err(ureq::Error::Status(c, r)) => {
                let msg = format!("server said {c} {}", r.status_text());
                return if c >= 500 || c == 429 || c == 408 { Err(msg) } else { Ok(format!("interrupted:{msg}")) };
            }
            Err(e) => return Err(e.to_string()),
        };
        if (300..400).contains(&r.status()) {
            let loc = r.header("location").ok_or("redirect without a location")?.to_string();
            url = join_url(&url, &loc);
            hops += 1;
            if hops > 10 {
                return Ok("interrupted:too many redirects".into());
            }
            continue;
        }
        break r;
    };
    let partial = resp.status() == 206;
    let len: i64 = resp.header("content-length").and_then(|s| s.parse().ok()).unwrap_or(-1);
    let full: i64 = if partial {
        resp.header("content-range").and_then(|s| s.rsplit('/').next()).and_then(|s| s.parse().ok()).unwrap_or(if len >= 0 { start as i64 + len } else { 0 })
    } else {
        len.max(0)
    };
    let mut f = std::fs::OpenOptions::new().create(true).write(true).append(partial).truncate(!partial).open(part).map_err(|e| format!("cannot write the file: {e}"))?;
    let mut got: i64 = if partial { start as i64 } else { 0 };
    job.got.store(got, Ordering::Relaxed);
    job.total.store(full, Ordering::Relaxed);
    let mut r = resp.into_reader();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match job.cmd.load(Ordering::Relaxed) {
            1 => {
                let _ = f.flush();
                return Ok("paused".into());
            }
            2 => {
                drop(f);
                let _ = std::fs::remove_file(part);
                return Ok("cancelled".into());
            }
            _ => {}
        }
        let n = r.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n]).map_err(|e| format!("cannot write the file: {e}"))?;
        got += n as i64;
        job.got.store(got, Ordering::Relaxed);
    }
    f.flush().map_err(|e| e.to_string())?;
    drop(f);
    if full > 0 && got < full {
        return Err(format!("connection ended at {got} of {full} bytes"));
    }
    finish(path, part, job, &spec.url)
}

fn finish(path: &std::path::Path, part: &std::path::Path, job: &Job, url: &str) -> Result<String, String> {
    let size = std::fs::metadata(part).map(|m| m.len() as i64).unwrap_or(0);
    job.got.store(size, Ordering::Relaxed);
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(part, path).map_err(|e| format!("cannot rename the .part file: {e}"))?;
    // "downloaded from the internet", so Windows still checks the file when it is opened
    #[cfg(windows)]
    {
        let host = url.split('?').next().unwrap_or("");
        let _ = std::fs::write(format!("{}:Zone.Identifier", path.display()), format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={host}\r\n"));
    }
    let _ = url;
    Ok("completed".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls() {
        assert_eq!(join_url("https://a.com/x/y?z", "/b"), "https://a.com/b");
        assert_eq!(join_url("https://a.com/x/y?z", "c"), "https://a.com/x/c");
        assert_eq!(join_url("https://a.com/x", "//cdn.b.com/f"), "https://cdn.b.com/f");
        assert_eq!(host_of("https://u@Dl.Ex.com:8080/a"), "dl.ex.com");
    }

    /// needs /tmp/dlserve.py on 127.0.0.1:8770 (slow server with Range support): cargo test live -- --ignored
    #[test]
    #[ignore]
    fn live() {
        let dir = std::env::temp_dir().join("dlown-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.bin");
        let spec = Spec { url: "http://127.0.0.1:8770/redir".into(), cookie: "a=b".into(), ua: "t".into(), referer: String::new(), proxy: None };
        let job = Job::default();
        let (s2, p2, j2) = (spec.clone(), path.clone(), job.clone());
        let t = std::thread::spawn(move || run(&s2, &p2, &j2));
        std::thread::sleep(Duration::from_secs(2));
        assert!(part_path(&path).exists(), ".part while running");
        assert!(!path.exists());
        job.cmd.store(1, Ordering::Relaxed);
        assert_eq!(t.join().unwrap(), "paused");
        let at = std::fs::metadata(part_path(&path)).unwrap().len();
        assert!(at > 0);
        let job = Job::default();
        assert_eq!(run(&spec, &path, &job), "completed");
        assert!(!part_path(&path).exists());
        assert_eq!(std::fs::read(&path).unwrap(), std::fs::read("/tmp/dlsrv/big.bin").unwrap());
        println!("paused at {at}, resumed and completed");
    }
}
