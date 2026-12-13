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
    let b1 = b.clone();
    glib::timeout_add_local_once(Duration::from_secs(8), move || check(&b1, false));
    let b2 = b.clone();
    glib::timeout_add_local(Duration::from_secs(3 * 3600), move || {
        check(&b2, false);
        glib::ControlFlow::Continue
    });
}
