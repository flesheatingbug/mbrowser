//! Profile passwords, the password / profile chooser at start (gate.html) and "Lock profile" (lock.html over
//! the whole window). Same rules and files as lib/profiles.js and lib/lock.js and the GTK4 port: a profile
//! password is `pw: {salt, hash}` in profiles.json, the lock password is lock.json in the profile folder; both
//! scrypt N=16384, r=8, p=1. This keeps casual onlookers out; it does not encrypt anything on disk.

use super::*;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use std::cell::Cell;

thread_local! {
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static FAILS: Cell<u32> = const { Cell::new(0) };
}

fn hash(pw: &str, salt: &[u8]) -> Vec<u8> {
    let p = scrypt::Params::new(14, 8, 1, 32).expect("scrypt params");
    let mut out = vec![0u8; 32];
    let _ = scrypt::scrypt(pw.as_bytes(), salt, &p, &mut out);
    out
}

pub fn make_pw(pw: &str) -> Value {
    let salt = vault::rand_bytes(16);
    json!({"salt": B64.encode(&salt), "hash": B64.encode(hash(pw, &salt))})
}

/// Does `pw` match a stored {salt, hash}? (No stored hash: anyone may pass.)
pub fn check(stored: &Value, pw: &str) -> bool {
    let (Some(s), Some(h)) = (stored["salt"].as_str(), stored["hash"].as_str()) else { return true };
    let (Ok(salt), Ok(want)) = (B64.decode(s), B64.decode(h)) else { return false };
    let got = hash(pw, &salt);
    got.len() == want.len() && got.iter().zip(&want).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0
}

/// The profile entry as the pages may see it (never the hash).
pub fn public(p: &Value) -> Value {
    let id = p["id"].as_str().unwrap_or("default");
    let name = p["name"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or(if id == "default" { "Default" } else { "Profile" });
    let color = p["color"].as_str().filter(|c| c.len() == 7 && c.starts_with('#')).unwrap_or("#5b8cff");
    json!({"id": id, "name": name, "color": color, "avatar": p["avatar"].as_str().unwrap_or(""), "locked": p["pw"].is_object()})
}

fn own_profile() -> Value {
    extra::profile_info(&extra::profile_id())
}

fn lock_file(b: &B) -> PathBuf {
    b.borrow().data.join("lock.json")
}

/// The password the lock screen asks for: the profile's own, else the one from Settings > Privacy.
fn lock_pw(b: &B) -> Option<Value> {
    let p = own_profile();
    if p["pw"].is_object() {
        return Some(p["pw"].clone());
    }
    read_json(&lock_file(b)).filter(|j| j["salt"].is_string() && j["hash"].is_string())
}

pub fn is_locked() -> bool {
    LOCKED.with(|l| l.get())
}

pub fn invoke(b: &B, ch: &str, a: &[Value]) -> Option<Value> {
    Some(match ch {
        "lock:info" => json!({"hasPassword": lock_pw(b).is_some()}),
        "lock:has" => {
            if own_profile()["pw"].is_object() {
                json!("profile")
            } else {
                json!(read_json(&lock_file(b)).is_some_and(|j| j["hash"].is_string()))
            }
        }
        "lock:set" => {
            if own_profile()["pw"].is_object() {
                return Some(json!({"ok": false, "error": "This profile has a password, so the lock screen uses it. Change it under Profiles."}));
            }
            if let Some(cur) = read_json(&lock_file(b)).filter(|j| j["hash"].is_string()) {
                if !check(&cur, &arg_str(a, 0)) {
                    return Some(json!({"ok": false, "error": "The current password is wrong."}));
                }
            }
            let next = arg_str(a, 1);
            if next.is_empty() {
                let _ = std::fs::remove_file(lock_file(b));
            } else {
                homenet::write_private(&lock_file(b), &make_pw(&next).to_string());
            }
            json!({"ok": true})
        }
        _ => return None,
    })
}

/// lock:unlock answers late after a wrong guess (400 ms more each time, at most 4 s).
pub fn async_invoke(b: &B, ch: &str, a: &[Value], src: &str, id: u64) -> bool {
    if ch != "lock:unlock" {
        return false;
    }
    let answer = |b: &B, v: Value| {
        if let Some(view) = view_for(b, src) {
            view.run_js(&format!("window.__res({id},{v});"));
        }
    };
    if !is_locked() {
        answer(b, json!({"ok": true}));
        return true;
    }
    let ok = lock_pw(b).map_or(true, |p| check(&p, &arg_str(a, 0)));
    if ok {
        FAILS.with(|f| f.set(0));
        answer(b, json!({"ok": true}));
        unlock_now(b);
        return true;
    }
    let n = FAILS.with(|f| {
        f.set(f.get() + 1);
        f.get()
    });
    let (b2, src) = (b.clone(), src.to_string());
    glib::timeout_add_local_once(Duration::from_millis((n * 400).min(4000) as u64), move || {
        if let Some(view) = view_for(&b2, &src) {
            view.run_js(&format!("window.__res({id},{{\"ok\":false}});"));
        }
    });
    true
}

// ---------------------------------------------------------------- locking

const PAUSE_JS: &str = "document.querySelectorAll('video,audio').forEach(function(m){try{if(!m.paused){m.dataset.mbLockPaused='1';m.pause()}if(!m.muted){m.dataset.mbLockMuted='1';m.muted=true}}catch(e){}})";
const RESUME_JS: &str = "document.querySelectorAll('video,audio').forEach(function(m){try{if(m.dataset.mbLockMuted){delete m.dataset.mbLockMuted;m.muted=false}if(m.dataset.mbLockPaused){delete m.dataset.mbLockPaused;m.play()}}catch(e){}})";

pub fn lock_now(b: &B) {
    if is_locked() {
        return;
    }
    LOCKED.with(|l| l.set(true));
    FAILS.with(|f| f.set(0));
    // with a password, the saved passwords lock too (a vault on a device key stays as it is)
    if lock_pw(b).is_some() && !b.borrow().x.vault.is_device() {
        b.borrow_mut().x.vault.lock();
    }
    // every window gets the cover; the current one last, so it keeps the keyboard
    let cur = b.borrow().wid;
    for w in crate::wins::all_wids(b).into_iter().filter(|w| *w != cur).chain([cur]) {
        crate::wins::in_win(b, w, || cover(b));
    }
}

fn cover(b: &B) {
    if b.borrow().mode.is_some() {
        hide_overlay(b, false);
    }
    let views: Vec<WebView> = b.borrow().tabs.iter().filter_map(|t| t.view.clone()).collect();
    for v in views {
        v.run_js(PAUSE_JS);
    }
    let have = b.borrow().lock_v.clone();
    let v = match have {
        Some(v) => {
            emit(&v, "lock:shown", json!([]));
            v
        }
        None => {
            let frameless = if b.borrow().frameless { "1" } else { "0" };
            // the name first: a borrow inside make_view's arguments lives until the end of the statement, and
            // make_view needs the state mutably ("RefCell already borrowed" crash on the lock button)
            let name = crate::wins::sname("lock", b.borrow().wid);
            let v = make_view(b, &name, &format!("my://chrome/lock.html?frameless={frameless}"), false, true, full_rect(b), true);
            b.borrow_mut().lock_v = Some(v.clone());
            v
        }
    };
    let _ = v.set_bounds(full_rect(b));
    let _ = v.set_visible(true);
    raise(&v);
    v.grab_focus();
    push(b);
}

/// The lock page finished loading: tell it to draw itself.
pub fn lock_loaded(b: &B) {
    if let Some(v) = b.borrow().lock_v.clone() {
        if is_locked() {
            emit(&v, "lock:shown", json!([]));
            v.grab_focus();
        }
    }
}

/// Views made while locked (a link opening a tab) would sit on top: put the cover back above them.
pub fn keep_on_top(b: &B) {
    if !is_locked() {
        return;
    }
    if let Some(v) = b.borrow().lock_v.clone() {
        let _ = v.set_bounds(full_rect(b));
        raise(&v);
    }
}

pub fn unlock_now(b: &B) {
    if !is_locked() {
        return;
    }
    LOCKED.with(|l| l.set(false));
    crate::wins::for_each(b, || {
        if let Some(v) = b.borrow().lock_v.clone() {
            let _ = v.set_visible(false);
        }
        let views: Vec<WebView> = b.borrow().tabs.iter().filter_map(|t| t.view.clone()).collect();
        for v in views {
            v.run_js(RESUME_JS);
        }
        push(b);
    });
    if let Some(v) = active_view(b) {
        v.grab_focus();
    }
    push(b);
}

// ---------------------------------------------------------------- at start: password / profile chooser

/// Does this start need gate.html (this profile's password, or "ask which profile at start")?
/// Returns the page's mode ("unlock" / "choose").
pub fn gate_mode() -> Option<&'static str> {
    let me = extra::profile_id();
    let explicit = std::env::args().any(|a| a.starts_with("--profile="));
    let passed = std::env::var("MB_UNLOCKED").ok().as_deref() == Some(me.as_str());
    std::env::remove_var("MB_UNLOCKED");
    let reg = read_json(&extra::base_dir().join("profiles.json")).unwrap_or(json!({}));
    let profiles: Vec<Value> = reg["profiles"].as_array().cloned().unwrap_or_default();
    let mine = profiles.iter().find(|p| p["id"].as_str() == Some(me.as_str())).cloned().unwrap_or(json!({}));
    let choose = !explicit && reg["askAtStart"].as_bool().unwrap_or(false) && profiles.len() > 1 && !passed;
    if choose {
        return Some("choose");
    }
    if !passed && mine["pw"].is_object() {
        return Some("unlock");
    }
    None
}

/// The gate page's calls. `Some(true)` = go on with this profile, `Some(false)` = quit (cancelled, or
/// another profile was started), `None` = keep asking.
pub fn gate_call(ch: &str, a: &[Value]) -> (Value, Option<bool>) {
    let me = extra::profile_id();
    let pfile = extra::base_dir().join("profiles.json");
    let reg = extra::load_profiles();
    match ch {
        "gate:list" => {
            let list: Vec<Value> = reg["profiles"].as_array().map(|a| a.iter().map(public).collect()).unwrap_or_default();
            (json!({"profiles": list, "current": me, "askAtStart": reg["askAtStart"].as_bool().unwrap_or(false)}), None)
        }
        "gate:choose" => {
            let id = arg_str(a, 0);
            let Some(p) = reg["profiles"].as_array().and_then(|l| l.iter().find(|p| p["id"].as_str() == Some(id.as_str())).cloned()) else {
                return (json!({"error": "Unknown profile."}), None);
            };
            if p["pw"].is_object() && !check(&p["pw"], &arg_str(a, 1)) {
                std::thread::sleep(Duration::from_millis(500));
                return (json!({"error": "Wrong password."}), None);
            }
            if let Some(r) = a.get(2).and_then(|v| v.as_bool()) {
                let mut reg = read_json(&pfile).filter(|v| v.is_object()).unwrap_or(json!({}));
                reg["askAtStart"] = json!(r);
                homenet::write_private(&pfile, &serde_json::to_string_pretty(&reg).unwrap_or_default());
            }
            if id == me {
                (json!({"ok": true}), Some(true))
            } else {
                // start the chosen profile (its password was just typed) and end this one
                extra::spawn_self(&[format!("--profile={id}")], Some(&id));
                (json!({"ok": true}), Some(false))
            }
        }
        "gate:cancel" => (Value::Null, Some(false)),
        _ => (Value::Null, None),
    }
}

/// gate.html with its preload, as one page (it is shown with `with_html`, so the mode goes in directly).
pub fn gate_html(root: &std::path::Path, mode: &str) -> String {
    let page = std::fs::read_to_string(root.join("gate.html")).unwrap_or_default();
    let page = page.replace("let mode = q.get('mode');", &format!("let mode = {};", json!(mode)));
    // shown from a string, so the logo goes in as data
    let logo = std::fs::read(root.join("assets/icons/white-m-128.png")).or_else(|_| std::fs::read(root.join("assets/icon.png"))).map(|d| format!("data:image/png;base64,{}", B64.encode(d))).unwrap_or_default();
    let page = page.replace("src=\"assets/icon.png\"", &format!("src=\"{logo}\""));
    let shim = r#"<script>
(function(){var P={},n=0;function post(o){try{window.ipc.postMessage(JSON.stringify(o))}catch(e){}}
window.__res=function(i,v){var r=P[i];delete P[i];if(r)r(v)};
function inv(ch,a){return new Promise(function(r){var i=++n;P[i]=r;post({k:'i',id:i,ch:ch,a:a})})}
window.gate={list:function(){return inv('gate:list',[])},choose:function(id,pw,rem){return inv('gate:choose',[id,pw,rem])},cancel:function(){post({k:'s',ch:'gate:cancel',a:[]})}};})();
</script>"#;
    match page.find("<head>") {
        Some(i) => format!("{}{shim}{}", &page[..i + 6], &page[i + 6..]),
        None => format!("{shim}{page}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passwords() {
        let p = make_pw("secret");
        assert!(check(&p, "secret"));
        assert!(!check(&p, "nope"));
        assert!(check(&json!({}), "anything"));
    }
}
