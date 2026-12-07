//! The setup wizard (my://welcome) and Settings > Profiles > Reset & recovery.
//! Same channels and answers as the Electron build (main.js `wizard:*`, `app:rerunWizard`, `app:resetAll`).
//! The wizard runs in a tab instead of its own window; "Start browsing" closes that tab.

use super::*;

thread_local! {
    /// A profile the wizard created and made the default: opened when the wizard finishes.
    static CREATED: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn answer(b: &B, src: &str, id: u64, v: Value) {
    if let Some(view) = view_for(b, src) {
        view.run_js(&format!("window.__res({id},{v});"));
    }
}

fn sync_ready(b: &B) -> bool {
    let br = b.borrow();
    !s_str(&br.settings, "sync.server").is_empty() && !s_str(&br.settings, "sync.token").is_empty()
}

fn tab_of(src: &str) -> Option<u32> {
    src.strip_prefix("tab:").and_then(|n| n.parse().ok())
}

/// Open the wizard (also used at start with --welcome, after a reset).
pub fn open(b: &B) {
    CREATED.with(|c| *c.borrow_mut() = None);
    new_tab(b, Some("my://welcome"), false, false);
}

fn status(b: &B, server_vault: Value) -> Value {
    let cur = extra::profile_id();
    let v = extra::load_profiles();
    let profiles: Vec<Value> = v["profiles"].as_array().map(|a| a.iter().map(lock::public).collect()).unwrap_or_default();
    let br = b.borrow();
    let st = &br.settings;
    let ready = !s_str(st, "sync.server").is_empty() && !s_str(st, "sync.token").is_empty();
    json!({
        "serverVault": server_vault,
        "profileId": cur,
        "profileName": extra::profile_info(&cur)["name"].as_str().unwrap_or("Default"),
        "profiles": profiles,
        "defaultProfile": v["default"].as_str().unwrap_or("default"),
        "openLastProfile": v["openLast"].as_bool().unwrap_or(false),
        "serverConfigured": ready,
        "syncAccount": if st["sync"]["account"].is_object() { st["sync"]["account"].clone() } else { json!({}) },
        "cloud": {"backend": "server", "ready": false, "connected": false, "unavailable": true, "builtin": {"gdrive": false, "onedrive": false}},
        "addingProfile": false,
        "vaultExists": br.x.vault.exists(),
        "vaultDeviceMode": br.x.vault.is_device(),
        "remember": s_bool(st, "passwords.remember", true),
        "safeStorageAvailable": false,
        "blockTrackers": s_bool(st, "privacy.blockTrackers", true),
        "searchEngines": st["search"]["engines"],
        "defaultEngine": st["search"]["default"],
    })
}

/// Channels answered at once. Returns None for anything else.
pub fn invoke(b: &B, ch: &str, a: &[Value]) -> Option<Value> {
    Some(match ch {
        "app:rerunWizard" => {
            open(b);
            json!({"ok": true})
        }
        "app:resetAll" => {
            // answer first so the page can close its dialog, then wipe everything and start again
            glib::timeout_add_local_once(Duration::from_millis(300), || reset_all());
            json!({"ok": true})
        }
        "sync:logout" => {
            data::apply_setting(b, "sync.token", json!(""));
            data::apply_setting(b, "sync.account", json!({}));
            json!(true)
        }
        "wizard:rename-profile" => {
            let name = arg_str(a, 0).trim().to_string();
            extra::profiles_invoke(b, "profiles:update", &[json!(extra::profile_id()), json!({"name": name})]).unwrap_or(json!({}))
        }
        "wizard:create-profile" => {
            let name = arg_str(a, 0).trim().to_string();
            let mut v = extra::load_profiles();
            let only_default = v["profiles"].as_array().is_some_and(|p| p.len() == 1 && p[0]["id"] == "default");
            if only_default {
                // after a reset only the bare Default exists: rename it instead of adding a second profile
                let r = extra::profiles_invoke(b, "profiles:update", &[json!("default"), json!({"name": name})]).unwrap_or(json!({}));
                if r["ok"].as_bool().unwrap_or(false) {
                    let mut v = extra::load_profiles();
                    v["default"] = json!("default");
                    extra::save_profiles(&v);
                }
                return Some(r);
            }
            let r = extra::profiles_invoke(b, "profiles:create", &[json!({"name": name})]).unwrap_or(json!({}));
            if let Some(id) = r["id"].as_str() {
                v = extra::load_profiles();
                v["default"] = json!(id);
                extra::save_profiles(&v);
                CREATED.with(|c| *c.borrow_mut() = Some(id.to_string()));
            }
            r
        }
        "wizard:set-default-profile" => {
            let id = { let s = arg_str(a, 0); if s.is_empty() { extra::profile_id() } else { s } };
            let mut v = extra::load_profiles();
            v["default"] = json!(id);
            extra::save_profiles(&v);
            json!({"ok": true})
        }
        "wizard:set-open-last" => {
            let mut v = extra::load_profiles();
            v["openLast"] = json!(a.get(0).and_then(|x| x.as_bool()).unwrap_or(false));
            extra::save_profiles(&v);
            json!({"ok": true})
        }
        _ => return None,
    })
}

/// Channels answered later (network, or closing the asking tab). Returns true when handled.
pub fn async_invoke(b: &B, ch: &str, a: &[Value], src: &str, id: u64) -> bool {
    let srcs = src.to_string();
    match ch {
        "wizard:status" => {
            let (server, token) = {
                let st = &b.borrow().settings;
                (s_str(st, "sync.server"), s_str(st, "sync.token"))
            };
            if !sync_ready(b) {
                let v = status(b, Value::Null);
                answer(b, src, id, v);
                return true;
            }
            let b2 = b.clone();
            vault::fetch_then(b, move || sync::call(&server, &token, "GET", "/api/vault", None, false), move |r| {
                let sv = match r {
                    Ok(r) => json!({"exists": r["exists"].as_bool().unwrap_or(false), "device": r["blob"]["device"].as_bool().unwrap_or(false)}),
                    Err(_) => Value::Null,
                };
                let v = status(&b2, sv);
                answer(&b2, &srcs, id, v);
            });
            true
        }
        "wizard:test-server" => {
            let base = arg_str(a, 0).trim().trim_end_matches('/').to_string();
            if base.is_empty() {
                answer(b, src, id, json!({"error": "Enter a server address."}));
                return true;
            }
            sync::job(b, srcs, id, move || match sync::agent().get(&format!("{base}/health")).call() {
                Ok(r) => json!({"ok": true, "status": r.status()}),
                Err(ureq::Error::Status(c, _)) => json!({"ok": true, "status": c}),
                Err(e) => json!({"error": format!("Cannot reach server: {e}")}),
            }, |_, _| {});
            true
        }
        "wizard:connect" => {
            let o = a.get(0).cloned().unwrap_or(json!({}));
            let base = o["server"].as_str().unwrap_or("").trim().trim_end_matches('/').to_string();
            if base.is_empty() {
                answer(b, src, id, json!({"error": "Enter the server address."}));
                return true;
            }
            data::apply_setting(b, "sync.server", json!(base));
            let device = sync::device_name(&b.borrow().settings);
            let user = o["username"].as_str().unwrap_or("").to_string();
            sync::job(b, srcs, id, move || {
                let mut r = sync::login(&base, &device, &o);
                if let Some(x) = r.as_object_mut() {
                    // the page does not need the token
                    if let Some(t) = x.remove("token") {
                        x.insert("_token".into(), t);
                    }
                }
                r
            }, move |b, v| {
                if let Some(t) = v["_token"].as_str() {
                    data::apply_setting(b, "sync.token", json!(t));
                    data::apply_setting(b, "sync.account", json!({"user": user, "profile": v["profile"]["name"].as_str().unwrap_or("")}));
                    sync::sync_soon(b);
                } else if v["error"].is_string() && v["error"].as_str().unwrap_or("").starts_with("Cannot reach") {
                    data::apply_setting(b, "sync.server", json!(""));
                }
            });
            true
        }
        "wizard:vault-setup" => {
            let o = a.get(0).cloned().unwrap_or(json!({}));
            if let Some(r) = o["remember"].as_bool() {
                data::apply_setting(b, "passwords.remember", json!(r));
            }
            if b.borrow().x.vault.exists() {
                answer(b, src, id, json!({"ok": true, "already": true}));
                return true;
            }
            if o["mode"] == "join" {
                return vault::async_invoke(b, "vault:join", &[o], src, id);
            }
            let v = vault::invoke(b, "vault:setup", &[o]).unwrap_or(json!({"error": "Could not create the vault."}));
            answer(b, src, id, v);
            true
        }
        "wizard:done" | "wizard:cancel" => {
            answer(b, src, id, json!({"ok": true}));
            let created = CREATED.with(|c| c.borrow_mut().take());
            let tab = tab_of(src);
            let b = b.clone();
            glib::timeout_add_local_once(Duration::from_millis(50), move || {
                if let Some(t) = tab {
                    close_tab(&b, t);
                }
                // a new default profile from the wizard opens in its own window
                if let Some(pid) = created.filter(|p| *p != extra::profile_id()) {
                    extra::spawn_self(&[format!("--profile={pid}")], None);
                }
            });
            true
        }
        _ => false,
    }
}

/// Settings > Profiles > Reset all data: the web engine holds files in the data folder while this copy
/// runs, so a marker is left and the next start (with the setup wizard) deletes everything first.
fn reset_all() {
    let base = extra::base_dir();
    let _ = std::fs::create_dir_all(&base);
    let _ = std::fs::write(reset_marker(), b"1");
    release_instance();
    // nothing of this run may be written back, so leave without saving
    extra::spawn_self(&["--welcome".to_string(), "--profile=default".to_string()], Some("default"));
    std::process::exit(0);
}

fn reset_marker() -> PathBuf {
    config_base().join("mbrowser-rs.reset")
}

/// At start: finish a "Reset all data" (retrying while the last copy's web engine lets go of its files).
pub fn finish_reset() {
    let m = reset_marker();
    if !m.exists() {
        return;
    }
    let base = extra::base_dir();
    for _ in 0..40 {
        let _ = std::fs::remove_dir_all(&base);
        if !base.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let _ = std::fs::remove_file(&m);
}
