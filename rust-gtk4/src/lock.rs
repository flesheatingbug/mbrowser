//! Profile passwords, the password / profile chooser at start, and "Lock profile" (a cover over every window).
//! Same rules and files as lib/profiles.js and lib/lock.js: a profile password is `pw: {salt, hash}` in
//! profiles.json, the lock password is lock.json in the profile folder; both scrypt N=16384, r=8, p=1.
//! This keeps casual onlookers out; it does not encrypt anything on disk.

use super::*;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use std::cell::Cell;

thread_local! {
    static LOCKED: Cell<bool> = const { Cell::new(false) };
    static FAILS: Cell<u32> = const { Cell::new(0) };
    /// per window: the cover, and which tabs were muted before
    static COVERS: RefCell<Vec<(u32, gtk::Widget)>> = const { RefCell::new(Vec::new()) };
    static MUTED: RefCell<Vec<(u32, bool)>> = const { RefCell::new(Vec::new()) };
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
    // every field filled in, so one odd entry in profiles.json cannot stop the Profiles page drawing the list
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

// ---------------------------------------------------------------- the settings page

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
                write_private(&lock_file(b), &make_pw(&next).to_string());
            }
            json!({"ok": true})
        }
        "lock:now" => {
            lock_now(b);
            json!(true)
        }
        _ => return None,
    })
}

pub fn write_private(p: &std::path::Path, text: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::fs::PermissionsExt;
    // an older file keeps its mode on open, so tighten it first
    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600));
    let _ = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p).and_then(|mut f| f.write_all(text.as_bytes()));
}

// ---------------------------------------------------------------- locking

const PAUSE_JS: &str = "document.querySelectorAll('video,audio').forEach(function(m){try{if(!m.paused){m.dataset.mbLockPaused='1';m.pause()}}catch(e){}})";
const RESUME_JS: &str = "document.querySelectorAll('video,audio').forEach(function(m){try{if(m.dataset.mbLockPaused){delete m.dataset.mbLockPaused;m.play()}}catch(e){}})";

pub fn lock_now(b: &B) {
    if is_locked() {
        return;
    }
    LOCKED.with(|l| l.set(true));
    FAILS.with(|f| f.set(0));
    let has_pw = lock_pw(b).is_some();
    // with a password, the saved passwords lock too (a vault on a device key stays as it is)
    if has_pw && !b.borrow().x.vault.is_device() {
        b.borrow_mut().x.vault.lock();
    }
    let tabs: Vec<(u32, WebView, bool)> = b.borrow().tabs.iter().map(|t| (t.id, t.view.clone(), t.muted)).collect();
    MUTED.with(|m| *m.borrow_mut() = tabs.iter().map(|t| (t.0, t.2)).collect());
    for (_, v, _) in &tabs {
        v.set_is_muted(true);
        v.run_js(PAUSE_JS);
    }
    let wins: Vec<(u32, Rc<Ui>)> = b.borrow().wins.iter().map(|w| (w.id, w.ui.clone())).collect();
    for (wid, ui) in wins {
        cover(b, wid, &ui, has_pw);
    }
    push(b);
}

fn cover(b: &B, wid: u32, ui: &Ui, has_pw: bool) {
    let Some(top) = ui.win.child().and_then(|c| c.downcast::<gtk::Overlay>().ok()) else { return };
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 18);
    bx.add_css_class("mb-lock");
    bx.set_halign(gtk::Align::Fill);
    bx.set_valign(gtk::Align::Fill);
    bx.set_hexpand(true);
    bx.set_vexpand(true);
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 14);
    inner.set_halign(gtk::Align::Center);
    inner.set_valign(gtk::Align::Center);
    inner.set_vexpand(true);
    let btn = gtk::Button::new();
    btn.add_css_class("mb-lockbtn");
    btn.set_child(Some(&icons::icon("lock", 78)));
    btn.set_halign(gtk::Align::Center);
    btn.set_tooltip_text(Some(if has_pw { "Enter the password to unlock" } else { "Unlock" }));
    inner.append(&btn);
    let entry = gtk::PasswordEntry::new();
    entry.set_placeholder_text(Some("Password"));
    entry.set_width_chars(22);
    entry.set_halign(gtk::Align::Center);
    let msg = gtk::Label::new(None);
    msg.add_css_class("mb-lockmsg");
    if has_pw {
        inner.append(&entry);
        inner.append(&msg);
    } else {
        let n = gtk::Label::new(Some("No lock password is set, so anyone can unlock this. Set one in Settings → Privacy."));
        n.add_css_class("dim-label");
        n.set_wrap(true);
        n.set_max_width_chars(44);
        n.set_justify(gtk::Justification::Center);
        inner.append(&n);
    }
    bx.append(&inner);
    let submit = {
        let (b, entry, msg) = (b.clone(), entry.clone(), msg.clone());
        Rc::new(move || try_unlock(&b, &entry, &msg, has_pw))
    };
    {
        let f = submit.clone();
        btn.connect_clicked(move |_| f());
    }
    {
        let f = submit.clone();
        entry.connect_activate(move |_| f());
    }
    top.add_overlay(&bx);
    // nothing under the cover takes clicks or keys; the tab titles are hidden too
    if let Some(col) = top.child() {
        col.set_sensitive(false);
    }
    ui.strip_scroll.set_visible(false);
    ui.menu.set_sensitive(false);
    ui.tl_btn.set_sensitive(false);
    COVERS.with(|c| c.borrow_mut().push((wid, bx.clone().upcast())));
    if has_pw {
        entry.grab_focus();
    } else {
        btn.grab_focus();
    }
}

fn try_unlock(b: &B, entry: &gtk::PasswordEntry, msg: &gtk::Label, has_pw: bool) {
    let pw = entry.text().to_string();
    if has_pw && pw.is_empty() {
        entry.grab_focus();
        return;
    }
    let ok = lock_pw(b).map_or(true, |s| check(&s, &pw));
    if ok {
        unlock_now(b);
        return;
    }
    // each wrong guess waits a little longer before the next one is taken
    let n = FAILS.with(|f| {
        f.set(f.get() + 1);
        f.get()
    });
    entry.set_text("");
    entry.set_sensitive(false);
    msg.set_text("Wrong password");
    let e = entry.clone();
    glib::timeout_add_local_once(Duration::from_millis((n * 400).min(4000) as u64), move || {
        e.set_sensitive(true);
        e.grab_focus();
    });
}

pub fn unlock_now(b: &B) {
    if !is_locked() {
        return;
    }
    LOCKED.with(|l| l.set(false));
    let covers = COVERS.with(|c| std::mem::take(&mut *c.borrow_mut()));
    for (wid, w) in covers {
        if let Some(top) = w.parent().and_then(|p| p.downcast::<gtk::Overlay>().ok()) {
            top.remove_overlay(&w);
            if let Some(col) = top.child() {
                col.set_sensitive(true);
            }
        }
        if let Some(ui) = win_ui(&b.borrow(), wid) {
            ui.strip_scroll.set_visible(true);
            ui.menu.set_sensitive(true);
            ui.tl_btn.set_sensitive(true);
        }
    }
    let muted = MUTED.with(|m| std::mem::take(&mut *m.borrow_mut()));
    let tabs: Vec<(u32, WebView, bool)> = b.borrow().tabs.iter().map(|t| (t.id, t.view.clone(), t.muted)).collect();
    for (id, v, now) in tabs {
        let was = muted.iter().find(|m| m.0 == id).map_or(now, |m| m.1);
        v.set_is_muted(was);
        v.run_js(RESUME_JS);
    }
    vault::auto_unlock(b);
    if let Some(v) = active_view(b) {
        v.grab_focus();
    }
    push(b);
}

/// A window opened while locked is covered as well.
pub fn window_opened(b: &B, wid: u32) {
    if !is_locked() {
        return;
    }
    let has_pw = lock_pw(b).is_some();
    if let Some(ui) = win_ui(&b.borrow(), wid) {
        cover(b, wid, &ui, has_pw);
    }
}

// ---------------------------------------------------------------- at start: password / profile chooser

/// Before any window opens: ask for this profile's password, or let the user pick a profile when
/// "ask at start" is on. Returns false when the browser should quit (cancelled, or another profile started).
pub fn gate() -> bool {
    let me = extra::profile_id();
    let explicit = std::env::args().any(|a| a.starts_with("--profile="));
    let passed = std::env::var("MB_UNLOCKED").ok().as_deref() == Some(me.as_str());
    std::env::remove_var("MB_UNLOCKED");
    let reg = read_json(&extra::base_dir().join("profiles.json")).unwrap_or(json!({}));
    let profiles: Vec<Value> = reg["profiles"].as_array().cloned().unwrap_or_default();
    let mine = profiles.iter().find(|p| p["id"].as_str() == Some(me.as_str())).cloned().unwrap_or(json!({}));
    let choose = !explicit && reg["askAtStart"].as_bool().unwrap_or(false) && profiles.len() > 1 && !passed;
    if !choose && (passed || !mine["pw"].is_object()) {
        return true;
    }
    let result: Rc<Cell<Option<bool>>> = Rc::new(Cell::new(None));
    let win = gtk::Window::new();
    win.set_title(Some("mbrowser"));
    win.set_default_size(420, -1);
    win.set_resizable(false);
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 12);
    for m in [bx.set_margin_top(24), bx.set_margin_bottom(24), bx.set_margin_start(28), bx.set_margin_end(28)] {
        let _ = m;
    }
    let head = gtk::Label::new(Some(if choose { "Choose a profile" } else { "This profile is locked" }));
    head.add_css_class("title-2");
    bx.append(&head);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::Single);
    let shown: Vec<Value> = if choose { profiles.clone() } else { vec![mine.clone()] };
    for p in &shown {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.set_margin_top(8);
        row.set_margin_bottom(8);
        row.set_margin_start(10);
        let dot = gtk::Label::new(Some("●"));
        let color = p["color"].as_str().unwrap_or("#5b8cff");
        dot.set_markup(&format!("<span foreground=\"{}\">●</span>", glib::markup_escape_text(color)));
        row.append(&dot);
        let name = gtk::Label::new(Some(p["name"].as_str().unwrap_or("Profile")));
        name.set_xalign(0.0);
        name.set_hexpand(true);
        row.append(&name);
        if p["pw"].is_object() {
            let l = gtk::Label::new(Some("password"));
            l.add_css_class("dim-label");
            l.set_margin_end(10);
            row.append(&l);
        }
        list.append(&row);
    }
    let idx = shown.iter().position(|p| p["id"].as_str() == Some(me.as_str())).unwrap_or(0);
    list.select_row(list.row_at_index(idx as i32).as_ref());
    bx.append(&list);
    let pw = gtk::PasswordEntry::new();
    pw.set_placeholder_text(Some("Profile password"));
    pw.set_show_peek_icon(true);
    bx.append(&pw);
    let ask = gtk::CheckButton::with_label("Ask which profile to use at start");
    ask.set_active(reg["askAtStart"].as_bool().unwrap_or(false));
    ask.set_visible(choose);
    bx.append(&ask);
    let err = gtk::Label::new(None);
    err.add_css_class("error");
    bx.append(&err);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_halign(gtk::Align::End);
    let quit_b = gtk::Button::with_label("Quit");
    let open_b = gtk::Button::with_label("Open");
    open_b.add_css_class("suggested-action");
    row.append(&quit_b);
    row.append(&open_b);
    bx.append(&row);
    win.set_child(Some(&bx));
    let sel = {
        let (list, shown) = (list.clone(), shown.clone());
        move || list.selected_row().and_then(|r| shown.get(r.index() as usize).cloned())
    };
    {
        let (pw, sel) = (pw.clone(), sel.clone());
        let upd = move || {
            let locked = sel().is_some_and(|p| p["pw"].is_object());
            pw.set_visible(locked);
            if locked {
                pw.grab_focus();
            }
        };
        upd();
        list.connect_row_selected(move |_, _| upd());
    }
    let go = {
        let (result, win, pw, err, ask, me) = (result.clone(), win.clone(), pw.clone(), err.clone(), ask.clone(), me.clone());
        Rc::new(move || {
            let Some(p) = sel() else { return };
            if p["pw"].is_object() && !check(&p["pw"], pw.text().as_str()) {
                pw.set_text("");
                err.set_text("Wrong password.");
                // a short wait before the next try, then the field takes keys again
                pw.set_sensitive(false);
                let pw = pw.clone();
                glib::timeout_add_local_once(Duration::from_millis(500), move || {
                    pw.set_sensitive(true);
                    pw.grab_focus();
                });
                return;
            }
            if choose {
                let mut reg = read_json(&extra::base_dir().join("profiles.json")).unwrap_or(json!({}));
                reg["askAtStart"] = json!(ask.is_active());
                write_private(&extra::base_dir().join("profiles.json"), &reg.to_string());
            }
            let id = p["id"].as_str().unwrap_or("default").to_string();
            if id == me {
                result.set(Some(true));
            } else {
                // start the chosen profile (its password was just typed) and end this one
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).arg(format!("--profile={id}")).env("MB_UNLOCKED", &id).spawn();
                }
                result.set(Some(false));
            }
            win.close();
        })
    };
    {
        let f = go.clone();
        open_b.connect_clicked(move |_| f());
    }
    {
        let f = go.clone();
        pw.connect_activate(move |_| f());
    }
    {
        let f = go.clone();
        list.connect_row_activated(move |_, _| f());
    }
    {
        let win = win.clone();
        quit_b.connect_clicked(move |_| win.close());
    }
    let l = glib::MainLoop::new(None, false);
    {
        let (l, result) = (l.clone(), result.clone());
        win.connect_close_request(move |_| {
            if result.get().is_none() {
                result.set(Some(false));
            }
            l.quit();
            glib::Propagation::Proceed
        });
    }
    win.present();
    l.run();
    result.get().unwrap_or(false)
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
