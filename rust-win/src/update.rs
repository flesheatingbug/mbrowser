//! Self-update. CI publishes every Windows build to the rolling "win-rust-latest" release with `win-build.json`
//! ({"build": N}); the build number is compiled in from `MB_BUILD`.
//! Updating downloads the zip, unpacks it into a folder next to the program, renames the running mbrowser.exe out
//! of the way (Windows allows renaming a running program, not replacing it), moves the new files in and restarts
//! with the same tabs (`--restore`). The old program is deleted at the next start.

use super::*;
use std::io::Read;

const BASE: &str = "https://github.com/flesheatingbug/mbrowser/releases/download/win-rust-latest";
pub const RELEASE_PAGE: &str = "https://github.com/flesheatingbug/mbrowser/releases/tag/win-rust-latest";

pub fn build() -> u32 {
    option_env!("MB_BUILD").and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).user_agent("mbrowser-rust-windows").build()
}

#[derive(Default)]
pub struct UpdState {
    pub busy: bool,
    pub available: u32,
    pub progress: f64,
}

/// The folder the program runs from, when it is an unpacked release (mbrowser.exe with app\ beside it).
fn install_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    (cfg!(windows) && dir.join("app").join("ui.html").exists()).then_some(dir)
}

fn chrome_views(b: &B) -> Vec<WebView> {
    let br = b.borrow();
    vec![br.tabs_v.clone(), br.tool_v.clone(), br.status_v.clone()]
}

fn latest() -> Result<u32, String> {
    if let Some(n) = std::env::var("MB_TEST_UPDATE").ok().and_then(|s| s.parse().ok()) {
        return Ok(n);
    }
    let text = agent().get(&format!("{BASE}/win-build.json")).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    v["build"].as_u64().map(|n| n as u32).ok_or_else(|| "no build number in the release".to_string())
}

fn info(n: u32) -> Value {
    json!({"build": n, "version": format!("build {n}"), "currentBuild": build(), "canInstall": install_dir().is_some(), "releaseUrl": RELEASE_PAGE})
}

/// Ask the release which build is newest; a newer one shows the pill in the status bar.
pub fn check(b: &B) {
    if b.borrow().x.upd.busy {
        return;
    }
    let b2 = b.clone();
    vault::fetch_then(b, || latest().map(|n| json!(n)), move |r| {
        if let Ok(n) = r {
            let n = n.as_u64().unwrap_or(0) as u32;
            if n > build() {
                b2.borrow_mut().x.upd.available = n;
                for v in chrome_views(&b2) {
                    emit(&v, "app:update-available", json!([info(n)]));
                }
            }
        }
    });
}

/// Main menu > Check for updates: install a newer build straight away, else say there is none.
pub fn check_and_install(b: &B) {
    let b2 = b.clone();
    vault::fetch_then(b, || latest().map(|n| json!(n)), move |r| match r {
        Ok(n) => {
            let n = n.as_u64().unwrap_or(0) as u32;
            if n > build() {
                b2.borrow_mut().x.upd.available = n;
                flash_status(&b2, &format!("Installing build {n}…"));
                install(&b2);
            } else {
                flash_status(&b2, &format!("mbrowser is up to date (build {}).", build()));
            }
        }
        Err(e) => flash_status(&b2, &format!("Could not check for updates: {e}")),
    });
}

/// Settings > About: "Check for updates".
pub fn update_info(b: &B, src: &str, id: u64) {
    sync::job(b, src.to_string(), id, || match latest() {
        Ok(n) => {
            let mut i = info(n.max(build()));
            i["upToDate"] = json!(n <= build());
            i
        }
        Err(e) => json!({"error": e}),
    }, |b, v| {
        if !v["upToDate"].as_bool().unwrap_or(true) {
            b.borrow_mut().x.upd.available = v["build"].as_u64().unwrap_or(0) as u32;
        }
    });
}

/// Download, unpack, swap and restart. `src`/`id` answer the page that asked (or nothing for the status pill).
pub fn install(b: &B) {
    let Some(dir) = install_dir() else {
        new_tab(b, Some(RELEASE_PAGE), false, false);
        return;
    };
    if b.borrow().x.upd.busy {
        return;
    }
    b.borrow_mut().x.upd.busy = true;
    let progress: Arc<Mutex<f64>> = Arc::new(Mutex::new(0.0));
    {
        let b = b.clone();
        let p = progress.clone();
        glib::timeout_add_local(Duration::from_millis(300), move || {
            if !b.borrow().x.upd.busy {
                return glib::ControlFlow::Break;
            }
            let pct = *p.lock().unwrap();
            for v in chrome_views(&b) {
                emit(&v, "app:update-downloading", json!([pct]));
            }
            let pages: Vec<WebView> = b.borrow().tabs.iter().filter(|t| t.url.starts_with("my://settings")).map(|t| t.view.clone()).collect();
            for v in pages {
                emit(&v, "app:dl-progress", json!([pct]));
            }
            glib::ControlFlow::Continue
        });
    }
    let b2 = b.clone();
    let p2 = progress.clone();
    vault::fetch_then(
        b,
        move || -> Result<Value, String> {
            let resp = agent().get(&format!("{BASE}/mbrowser-rust-windows-x64.zip")).call().map_err(|e| e.to_string())?;
            let total: u64 = resp.header("content-length").and_then(|s| s.parse().ok()).unwrap_or(0);
            let mut r = resp.into_reader();
            let mut data = Vec::new();
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = r.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&buf[..n]);
                if total > 0 {
                    *p2.lock().unwrap() = data.len() as f64 / total as f64;
                }
            }
            if data.len() < 500_000 || (total > 0 && data.len() as u64 != total) {
                return Err("the download was incomplete".into());
            }
            let stage = dir.join(".update");
            let _ = std::fs::remove_dir_all(&stage);
            let mut z = zip::ZipArchive::new(std::io::Cursor::new(data)).map_err(|e| e.to_string())?;
            z.extract(&stage).map_err(|e| e.to_string())?;
            let new_exe = stage.join("mbrowser.exe");
            if !new_exe.exists() || !stage.join("app").join("ui.html").exists() {
                return Err("the update is missing files".into());
            }
            // the running program can be renamed but not overwritten
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let old = exe.with_extension("old.exe");
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&exe, &old).map_err(|e| format!("can't move the old program aside ({e})"))?;
            if let Err(e) = std::fs::rename(&new_exe, &exe) {
                let _ = std::fs::rename(&old, &exe);
                return Err(e.to_string());
            }
            let app = dir.join("app");
            let app_old = dir.join(".app-old");
            let _ = std::fs::remove_dir_all(&app_old);
            let _ = std::fs::rename(&app, &app_old);
            std::fs::rename(stage.join("app"), &app).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir_all(&app_old);
            let _ = std::fs::remove_dir_all(&stage);
            Ok(json!(exe.to_string_lossy()))
        },
        move |r| {
            b2.borrow_mut().x.upd.busy = false;
            match r {
                Ok(exe) => {
                    save_all(&b2.borrow());
                    release_instance();
                    match std::process::Command::new(exe.as_str().unwrap_or("")).args([format!("--profile={}", extra::profile_id()), "--restore".to_string()]).spawn() {
                        Ok(_) => quit(),
                        Err(e) => flash_status(&b2, &format!("Update installed; restart mbrowser to use it ({e}).")),
                    }
                }
                Err(e) => {
                    flash_status(&b2, &format!("Update failed: {e}"));
                    let n = b2.borrow().x.upd.available;
                    for v in chrome_views(&b2) {
                        emit(&v, "app:update-available", json!([info(n)]));
                    }
                }
            }
        },
    );
}

/// Clean up after an update, then check shortly after start and every few hours.
pub fn init(b: &B) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(exe.with_extension("old.exe"));
    }
    let b1 = b.clone();
    glib::timeout_add_local_once(Duration::from_secs(8), move || {
        if s_bool(&b1.borrow().settings, "general.autoUpdate", true) {
            check(&b1);
        }
    });
    let b2 = b.clone();
    glib::timeout_add_local(Duration::from_secs(3 * 3600), move || {
        if s_bool(&b2.borrow().settings, "general.autoUpdate", true) {
            check(&b2);
        }
        glib::ControlFlow::Continue
    });
}
