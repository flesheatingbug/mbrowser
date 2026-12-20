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
            if n > build() && STAGED.with(|s| s.get()) < n {
                b2.borrow_mut().x.upd.available = n;
                for v in chrome_views(&b2) {
                    emit(&v, "app:update-available", json!([info(n)]));
                }
                // fetch it in the background; the status bar then says "Restart to update"
                if install_dir().is_some() {
                    install_with(&b2, false);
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
                flash_status(&b2, &format!("Downloading build {n}…"));
                install_with(&b2, false);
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

thread_local! {
    /// a downloaded build waiting in `.update` (applied by "Restart to update", or when the browser closes)
    static STAGED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Download the zip and unpack it into `<dir>\.update` (the running program is not touched).
fn stage(dir: &std::path::Path, p2: &Arc<Mutex<f64>>) -> Result<(), String> {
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
    if !stage.join("mbrowser.exe").exists() || !stage.join("app").join("ui.html").exists() {
        return Err("the update is missing files".into());
    }
    Ok(())
}

/// Swap the unpacked build in: the running program can be renamed but not overwritten.
fn apply(dir: &std::path::Path) -> Result<PathBuf, String> {
    let stage = dir.join(".update");
    let new_exe = stage.join("mbrowser.exe");
    if !new_exe.exists() {
        return Err("no update is waiting".into());
    }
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
    // the debug symbols, so crash reports in the log name the code (mbrowser_win.pdb next to the exe)
    let pdb = stage.join("mbrowser_win.pdb");
    if pdb.exists() {
        let _ = std::fs::copy(&pdb, dir.join("mbrowser_win.pdb"));
    }
    let _ = std::fs::remove_dir_all(&app_old);
    let _ = std::fs::remove_dir_all(&stage);
    Ok(exe)
}

fn restart_into(b: &B, exe: &std::path::Path) {
    save_all(&b.borrow());
    release_instance();
    match std::process::Command::new(exe).args([format!("--profile={}", extra::profile_id()), "--restore".to_string()]).spawn() {
        Ok(_) => quit(),
        Err(e) => flash_status(b, &format!("Update installed; restart mbrowser to use it ({e}).")),
    }
}

/// Called as the browser closes: a downloaded update goes in now, so the next start runs it.
pub fn apply_on_quit() {
    if STAGED.with(|s| s.get()) == 0 {
        return;
    }
    if let Some(dir) = install_dir() {
        let _ = apply(&dir);
    }
}

/// Install a newer build. `restart_now` = the user asked to install (Settings > About, the green pill):
/// restart straight away. Otherwise (Check for updates, the blue pill) only download it, then the status bar
/// offers "Restart to update"; it also goes in when the browser is closed.
pub fn install_with(b: &B, restart_now: bool) {
    let Some(dir) = install_dir() else {
        new_tab(b, Some(RELEASE_PAGE), false, false);
        return;
    };
    let staged = STAGED.with(|s| s.get());
    if staged > 0 && staged >= b.borrow().x.upd.available {
        if restart_now {
            match apply(&dir) {
                Ok(exe) => restart_into(b, &exe),
                Err(e) => flash_status(b, &format!("Update failed: {e}")),
            }
        }
        return;
    }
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
            let pages: Vec<WebView> = b.borrow().tabs.iter().filter(|t| t.url.starts_with("my://settings")).filter_map(|t| t.view.clone()).collect();
            for v in pages {
                emit(&v, "app:dl-progress", json!([pct]));
            }
            glib::ControlFlow::Continue
        });
    }
    let b2 = b.clone();
    let p2 = progress.clone();
    let d2 = dir.clone();
    vault::fetch_then(
        b,
        move || stage(&d2, &p2).map(|_| json!(true)),
        move |r| {
            b2.borrow_mut().x.upd.busy = false;
            let n = b2.borrow().x.upd.available;
            match r {
                Ok(_) => {
                    STAGED.with(|s| s.set(n.max(1)));
                    if restart_now {
                        match apply(&dir) {
                            Ok(exe) => restart_into(&b2, &exe),
                            Err(e) => flash_status(&b2, &format!("Update failed: {e}")),
                        }
                        return;
                    }
                    flash_status(&b2, &format!("Build {n} is downloaded: restart to update (or it goes in when you close mbrowser)."));
                    for v in chrome_views(&b2) {
                        emit(&v, "app:update-ready", json!([info(n)]));
                    }
                    let pages: Vec<WebView> = b2.borrow().tabs.iter().filter(|t| t.url.starts_with("my://settings")).filter_map(|t| t.view.clone()).collect();
                    for v in pages {
                        emit(&v, "app:update-ready", json!([info(n)]));
                    }
                }
                Err(e) => {
                    flash_status(&b2, &format!("Update failed: {e}"));
                    for v in chrome_views(&b2) {
                        emit(&v, "app:update-available", json!([info(n)]));
                    }
                }
            }
        },
    );
}

pub fn install(b: &B) {
    install_with(b, true);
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
