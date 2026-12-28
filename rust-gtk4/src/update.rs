//! Self-update for the AppImage. CI publishes every build to the rolling "gtk4-latest" release together with
//! `gtk4-build.json` ({"build": N}); the build number is compiled in from `MB_BUILD`.
//! Updating downloads the new AppImage next to the running one, checks it, swaps it in and restarts with
//! the same tabs (`--restore`).

use super::*;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

const BASE: &str = "https://github.com/flesheatingbug/mbrowser/releases/download/gtk4-latest";
pub const RELEASE_PAGE: &str = "https://github.com/flesheatingbug/mbrowser/releases/tag/gtk4-latest";

pub fn build() -> u32 {
    option_env!("MB_BUILD").and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).user_agent("mbrowser-gtk4").build()
}

/// Run `work` on a worker thread and hand its result to `done` on the GTK thread.
fn background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    let slot: Arc<Mutex<Option<T>>> = Arc::new(Mutex::new(None));
    let s2 = slot.clone();
    std::thread::spawn(move || {
        let r = work();
        *s2.lock().unwrap() = Some(r);
    });
    let mut done = Some(done);
    glib::timeout_add_local(Duration::from_millis(200), move || {
        let r = slot.lock().unwrap().take();
        match r {
            Some(r) => {
                if let Some(d) = done.take() {
                    d(r);
                }
                glib::ControlFlow::Break
            }
            None => glib::ControlFlow::Continue,
        }
    });
}

fn banner(b: &B, text: &str, action: Option<&str>) {
    b.borrow_mut().upd.restart = false;
    let ui = b.borrow().ui.clone();
    ui.upd_label.set_text(text);
    match action {
        Some(a) => {
            ui.upd_go.set_label(a);
            ui.upd_go.set_visible(true);
        }
        None => ui.upd_go.set_visible(false),
    }
    ui.upd_rev.set_reveal_child(true);
}

pub fn hide(b: &B) {
    let ui = b.borrow().ui.clone();
    ui.upd_rev.set_reveal_child(false);
}

/// Ask the release which build is newest. `manual` also reports "up to date" and errors.
pub fn check(b: &B, manual: bool) {
    if b.borrow().upd.busy {
        return;
    }
    b.borrow_mut().upd.busy = true;
    if manual {
        banner(b, "Checking for updates…", None);
    }
    let b = b.clone();
    background(
        || -> Result<u32, String> {
            let text = agent().get(&format!("{BASE}/gtk4-build.json")).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())?;
            let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            v["build"].as_u64().map(|n| n as u32).ok_or_else(|| "no build number in the release".to_string())
        },
        move |r| {
            b.borrow_mut().upd.busy = false;
            let cur = build();
            match r {
                Ok(n) if n > cur => {
                    b.borrow_mut().upd.available = n;
                    if !manual && b.borrow().upd.restart {
                        return;
                    }
                    let have = if cur == 0 { "a local build".to_string() } else { format!("build {cur}") };
                    banner(&b, &format!("mbrowser build {n} is available (you have {have})."), Some("Update and restart"));
                }
                Ok(_) => {
                    if manual {
                        banner(&b, &format!("You're up to date (build {cur})."), None);
                        let b = b.clone();
                        glib::timeout_add_local_once(Duration::from_secs(4), move || hide(&b));
                    }
                }
                Err(e) => {
                    if manual {
                        banner(&b, &format!("Couldn't check for updates: {e}"), None);
                    }
                }
            }
        },
    );
}

/// The About page's "Check for updates": answered when the release has been asked.
pub fn update_info(b: &B, src: &str, id: u64) {
    let src = src.to_string();
    sync::job(b, src, id, || {
        let r = agent().get(&format!("{BASE}/gtk4-build.json")).call().map_err(|e| e.to_string()).and_then(|r| r.into_string().map_err(|e| e.to_string()));
        match r.and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string())) {
            Ok(v) => {
                let n = v["build"].as_u64().unwrap_or(0) as u32;
                json!({"upToDate": n <= build(), "build": if n > build() { n } else { build() }, "canInstall": std::env::var("APPIMAGE").is_ok(), "releaseUrl": RELEASE_PAGE})
            }
            Err(e) => json!({"error": e}),
        }
    }, |b, v| {
        if let Some(n) = v["build"].as_u64() {
            if !v["upToDate"].as_bool().unwrap_or(true) {
                b.borrow_mut().upd.available = n as u32;
            }
        }
    });
}

#[derive(Default)]
pub struct Upd {
    pub busy: bool,
    pub available: u32,
    /// The banner's button restarts mbrowser (WebKit was replaced) instead of installing an update.
    restart: bool,
    /// WebKit's library as it was when we started, and whether the user has been told it changed.
    webkit: Option<(PathBuf, FileId)>,
    webkit_told: bool,
}

// ---------------------------------------------------------------- WebKit replaced while we run

/// device, inode, size, modified: a package update writes a new file, so at least the inode changes
type FileId = (u64, u64, u64, i64);

fn file_id(p: &std::path::Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino(), m.size(), m.mtime()))
}

/// The path of the WebKitGTK library this process runs with, out of the text of /proc/self/maps.
fn webkit_path(maps: &str) -> Option<PathBuf> {
    maps.lines().find_map(|l| {
        let p = &l[l.find('/')?..];
        p.contains("/libwebkitgtk-6.0.so").then(|| PathBuf::from(p.trim_end_matches(" (deleted)")))
    })
}

/// WebKit comes from the system and starts a program of its own for the pages. When a system update replaces it
/// while we run, our half is the old version and new page processes are the new one: they crash at once and
/// every page stays empty until a restart ("Received invalid message" and "page process ended" in the log).
fn webkit_replaced(b: &B) -> bool {
    let br = b.borrow();
    let Some((path, id)) = &br.upd.webkit else { return false };
    // missing = the update is still being installed; restarting now would fail
    file_id(path).is_some_and(|now| now != *id)
}

/// Offer a restart when WebKit was replaced: once by itself (`crashed` false), and again whenever a page crashes.
pub fn check_webkit(b: &B, crashed: bool) {
    if !crashed && b.borrow().upd.webkit_told || b.borrow().upd.busy || !webkit_replaced(b) {
        return;
    }
    if !b.borrow().upd.webkit_told {
        crate::log::log("WebKitGTK was replaced by a system update while mbrowser was running: restart needed");
    }
    banner(b, "A system update replaced WebKit, the part that shows web pages. Pages may stay empty until you restart mbrowser.", Some("Restart mbrowser"));
    let mut br = b.borrow_mut();
    br.upd.webkit_told = true;
    br.upd.restart = true;
}

/// The banner's button.
pub fn go(b: &B) {
    if !b.borrow().upd.restart {
        install(b);
        return;
    }
    // write everything first: the new copy reads the files as it starts
    save_all(&b.borrow());
    extra::spawn_self(&[format!("--profile={}", extra::profile_id()), "--restore".into()], None);
    quit();
}

/// Download the new AppImage, swap it in for the running one and restart.
pub fn install(b: &B) {
    let Ok(current) = std::env::var("APPIMAGE") else {
        // not started from an AppImage (e.g. cargo run): just show where the download is
        let _ = crate::log::cmd("xdg-open").arg(RELEASE_PAGE).spawn();
        hide(b);
        return;
    };
    if b.borrow().upd.busy {
        return;
    }
    b.borrow_mut().upd.busy = true;
    banner(b, "Downloading update…", None);
    let progress: Arc<Mutex<(u64, u64)>> = Arc::new(Mutex::new((0, 0)));
    // show the progress while the download runs
    {
        let b = b.clone();
        let p = progress.clone();
        glib::timeout_add_local(Duration::from_millis(300), move || {
            if !b.borrow().upd.busy {
                return glib::ControlFlow::Break;
            }
            let (got, total) = *p.lock().unwrap();
            let ui = b.borrow().ui.clone();
            ui.upd_label.set_text(&if total > 0 {
                format!("Downloading update… {}% ({:.1} of {:.1} MB)", got * 100 / total, got as f64 / 1e6, total as f64 / 1e6)
            } else {
                format!("Downloading update… {:.1} MB", got as f64 / 1e6)
            });
            glib::ControlFlow::Continue
        });
    }
    let target = PathBuf::from(&current);
    let b = b.clone();
    background(
        move || -> Result<PathBuf, String> {
            let part = target.with_file_name(format!(".{}.update", target.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()));
            let resp = agent().get(&format!("{BASE}/mbrowser-gtk4-x86_64.AppImage")).call().map_err(|e| e.to_string())?;
            let total: u64 = resp.header("content-length").and_then(|s| s.parse().ok()).unwrap_or(0);
            progress.lock().unwrap().1 = total;
            let mut r = resp.into_reader();
            let mut f = std::fs::File::create(&part).map_err(|e| format!("can't write next to the AppImage ({e})"))?;
            let mut buf = vec![0u8; 64 * 1024];
            let mut got = 0u64;
            let mut head = Vec::new();
            loop {
                let n = r.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                if head.len() < 4 {
                    head.extend_from_slice(&buf[..n.min(4)]);
                }
                f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                got += n as u64;
                progress.lock().unwrap().0 = got;
            }
            drop(f);
            // a real AppImage is an ELF program of a few MB; anything else (an error page) is thrown away
            if !head.starts_with(b"\x7fELF") || got < 1_000_000 || (total > 0 && got != total) {
                let _ = std::fs::remove_file(&part);
                return Err("the download was incomplete".into());
            }
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
            // replacing the file is safe while it runs: this process keeps the old copy open
            std::fs::rename(&part, &target).map_err(|e| e.to_string())?;
            Ok(target)
        },
        move |r| {
            b.borrow_mut().upd.busy = false;
            match r {
                Ok(path) => {
                    banner(&b, "Update installed. Restarting…", None);
                    save_all(&b.borrow());
                    match crate::log::cmd(&path).arg("--restore").spawn() {
                        Ok(_) => quit(),
                        Err(e) => banner(&b, &format!("Update installed; restart mbrowser to use it ({e})."), None),
                    }
                }
                Err(e) => {
                    crate::log::log(&format!("update failed: {e}"));
                    banner(&b, &format!("Update failed: {e}"), Some("Try again"))
                }
            }
        },
    );
}

/// Check shortly after start and then every few hours.
pub fn init(b: &B) {
    let webkit = std::fs::read_to_string("/proc/self/maps").ok().and_then(|m| webkit_path(&m)).and_then(|p| file_id(&p).map(|id| (p, id)));
    b.borrow_mut().upd.webkit = webkit;
    let b3 = b.clone();
    glib::timeout_add_local(Duration::from_secs(30), move || {
        check_webkit(&b3, false);
        glib::ControlFlow::Continue
    });
    let b1 = b.clone();
    glib::timeout_add_local_once(Duration::from_secs(8), move || check(&b1, false));
    let b2 = b.clone();
    glib::timeout_add_local(Duration::from_secs(3 * 3600), move || {
        check(&b2, false);
        glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_webkit_in_maps() {
        let maps = "55d0-55d1 r-xp 00000000 00:1f 12 /usr/bin/mbrowser-gtk4\n7f00-7f01 r--p 00000000 00:1f 99                         /usr/lib/libwebkitgtk-6.0.so.4.13.8\n7f02-7f03 rw-p 00000000 00:00 0 \n";
        assert_eq!(webkit_path(maps), Some(PathBuf::from("/usr/lib/libwebkitgtk-6.0.so.4.13.8")));
        assert_eq!(webkit_path("7f00-7f01 r--p 0 00:1f 99 /usr/lib/libwebkitgtk-6.0.so.4 (deleted)"), Some(PathBuf::from("/usr/lib/libwebkitgtk-6.0.so.4")));
        assert_eq!(webkit_path("7f02-7f03 rw-p 00000000 00:00 0 [heap]"), None);
    }
}
