//! Saving and filling passwords on web pages, as main.js does it in the Electron version: page-preload.js
//! reports login forms (`pw:form`), the focused login field (`pw:focus`), what was typed (`pw:captured`), and
//! overlay.html shows the fill list, the save bubble and the unlock prompt (`pw:action`).

use super::*;

#[derive(Default)]
pub struct PwState {
    /// a login that was just typed, waiting for "Save password?"
    pending: Option<Pending>,
    /// where the fill list goes (page coordinates of the focused field)
    field: Option<(u32, f64, f64)>,
    /// no fill list until then (ms), right after filling
    suppress: u64,
    /// tabs that were already asked to unlock on their current page
    asked: Vec<u32>,
    /// tabs with a login form now
    forms: Vec<u32>,
    blur_gen: u32,
}

#[derive(Clone)]
struct Pending {
    origin: String,
    host: String,
    username: String,
    password: String,
    mode: &'static str,
    existing: Option<String>,
    at: u64,
    shown: bool,
}

fn enabled(b: &B) -> bool {
    s_bool(&b.borrow().settings, "passwords.enabled", true)
}

fn sync_ready(b: &B) -> bool {
    let st = &b.borrow().settings;
    !s_str(st, "sync.server").is_empty() && !s_str(st, "sync.token").is_empty()
}

fn tab_url(b: &B, tab: u32) -> Option<String> {
    b.borrow().tabs.iter().find(|t| t.id == tab).map(|t| t.url.clone())
}

fn tab_origin(b: &B, tab: u32) -> Option<String> {
    tab_url(b, tab).and_then(|u| vault::origin_of(&u))
}

fn is_private(b: &B, tab: u32) -> bool {
    b.borrow().tabs.iter().find(|t| t.id == tab).is_some_and(|t| t.private)
}

/// "Never for this site": a full address, an origin or a host name; a site and its subdomains match.
fn never(b: &B, origin: &str) -> bool {
    let host = host_of(origin);
    let host = host.split(':').next().unwrap_or("").to_string();
    if host.is_empty() {
        return false;
    }
    let list = b.borrow().settings["passwords"]["neverSave"].as_array().cloned().unwrap_or_default();
    list.iter().filter_map(|x| x.as_str()).any(|x| {
        let x = x.trim().to_lowercase();
        let u = if x.contains("://") { x.clone() } else { format!("https://{x}") };
        let h = host_of(&u);
        let h = h.split(':').next().unwrap_or("");
        !h.is_empty() && (host == h || host.ends_with(&format!(".{h}")))
    })
}

impl PwState {
    /// Has a login form (the key button in the address bar).
    pub fn has(&self, tab: u32) -> bool {
        self.forms.contains(&tab)
    }
}

/// A tab started loading another page.
pub fn page_changed(b: &B, tab: u32) {
    let mut br = b.borrow_mut();
    br.x.pw.asked.retain(|t| *t != tab);
    br.x.pw.forms.retain(|t| *t != tab);
}

fn mode_is(b: &B, view: &str) -> bool {
    let br = b.borrow();
    br.mode.as_deref() == Some("pw") && br.x.pw_view == view
}

fn show(b: &B, data: Value) {
    let (w, _) = size(b);
    let view = data["view"].as_str().unwrap_or("").to_string();
    let pr = page_rect(b);
    let (x, y) = (pr.position.to_logical::<f64>(1.0).x, pr.position.to_logical::<f64>(1.0).y);
    let r = if view == "fill" {
        let rows = data["items"].as_array().map(|a| a.len()).unwrap_or(0) + data["locked"].as_bool().map_or(0, |l| l as usize) + data["empty"].as_bool().map_or(0, |l| l as usize) + 1;
        let px = (x + data["x"].as_f64().unwrap_or(0.0)).min(w - 330.0).max(0.0);
        (px, y + data["y"].as_f64().unwrap_or(0.0), 320.0, rows as f64 * 40.0 + 12.0)
    } else {
        let h = if view == "save" {
            196.0 + if data["needsCreate"].as_bool().unwrap_or(false) { 100.0 } else if data["needsUnlock"].as_bool().unwrap_or(false) { 56.0 } else { 0.0 }
        } else {
            224.0
        };
        ((w - 392.0).max(0.0), y, 384.0, h)
    };
    b.borrow_mut().x.pw_view = view;
    if debug() {
        eprintln!("pw: show {} at {:?}", data["view"], r);
    }
    show_overlay(b, "pw", data, r);
}

fn maybe_show_save(b: &B) {
    if debug() {
        eprintln!("pw: maybe_show_save pending={}", b.borrow().x.pw.pending.is_some());
    }
    let p = {
        let mut br = b.borrow_mut();
        let Some(p) = br.x.pw.pending.as_mut() else { return };
        if p.shown {
            return;
        }
        p.shown = true;
        p.clone()
    };
    let (exists, unlocked) = {
        let br = b.borrow();
        (br.x.vault.exists(), br.x.vault.unlocked())
    };
    show(b, json!({"view": "save", "host": p.host, "username": p.username, "mode": p.mode,
        "needsCreate": !exists && sync_ready(b), "needsUnlock": exists && !unlocked}));
}

fn show_fill(b: &B, tab: u32, left: f64, bottom: f64, force: bool) {
    if now_ms() < b.borrow().x.pw.suppress {
        return;
    }
    if !b.borrow().x.vault.exists() || !enabled(b) {
        return;
    }
    let Some(origin) = tab_origin(b, tab) else { return };
    {
        let br = b.borrow();
        if br.mode.is_some() && !(br.mode.as_deref() == Some("pw") && br.x.pw_view == "fill") {
            return;
        }
    }
    if !b.borrow().x.vault.unlocked() {
        if force {
            show(b, json!({"view": "fill", "items": [], "locked": true, "x": 0, "y": 0}));
            return;
        }
        let ask = {
            let mut br = b.borrow_mut();
            let ask = !br.x.vault.is_device() && !br.x.pw.asked.contains(&tab);
            if ask {
                br.x.pw.asked.push(tab);
            }
            ask
        };
        if ask {
            let keep = s_bool(&b.borrow().settings, "passwords.remember", true);
            show(b, json!({"view": "unlock", "after": "fill", "keep": keep}));
        }
        return;
    }
    let (x, y) = (left, bottom + 4.0);
    b.borrow_mut().x.pw.field = Some((tab, x, y));
    let entries = b.borrow().x.vault.find_by_origin(&origin);
    let items: Vec<Value> = entries.iter().map(|e| json!({"id": e["id"], "name": e["name"], "username": e["username"].as_str().filter(|s| !s.is_empty()).unwrap_or("(no username)")})).collect();
    if items.is_empty() && !force {
        if mode_is(b, "fill") {
            hide_overlay(b, false);
        }
        return;
    }
    // one saved login: fill it straight away (not when the key button asked for the list)
    if items.len() == 1 && !force {
        let id = entries[0]["id"].as_str().unwrap_or("").to_string();
        let pw = b.borrow().x.vault.reveal(&id);
        if let Some(pw) = pw {
            b.borrow_mut().x.pw.suppress = now_ms() + 3000;
            fill_tab(b, tab, &json!({"username": entries[0]["username"], "password": pw}));
            return;
        }
    }
    show(b, json!({"view": "fill", "items": items, "empty": items.is_empty(), "x": x, "y": y}));
}

fn fill_tab(b: &B, tab: u32, d: &Value) {
    if let Some(v) = view_for(b, &format!("tab:{tab}")) {
        emit(&v, "pw:fill", json!([d]));
    }
}

/// Messages from a web page (page-preload.js). Returns true when handled.
/// `page` is the address of the page that sent it (WebView2 reports it with the message): a password offered as the
/// page is left must be saved for that page, not for the one the tab is going to.
pub fn page_send(b: &B, tab: u32, page: &str, ch: &str, a: &[Value]) -> bool {
    match ch {
        "pw:captured" => captured(b, tab, page, a.first().cloned().unwrap_or(Value::Null)),
        "pw:form" => {
            let has = a.first().and_then(|v| v.as_bool()).unwrap_or(false);
            let changed = {
                let mut br = b.borrow_mut();
                let was = br.x.pw.forms.contains(&tab);
                if has && !was {
                    br.x.pw.forms.push(tab);
                } else if !has {
                    br.x.pw.forms.retain(|t| *t != tab);
                }
                was != has
            };
            if changed {
                push(b);
                let (active, exists, unlocked) = {
                    let br = b.borrow();
                    (br.active == tab, br.x.vault.exists(), br.x.vault.unlocked())
                };
                if has && active && exists && !unlocked && enabled(b) && !is_private(b, tab) {
                    show_fill(b, tab, 0.0, 0.0, false);
                }
            }
        }
        "pw:focus" => {
            let r = a.first().cloned().unwrap_or(Value::Null);
            if b.borrow().active == tab && r.is_object() {
                show_fill(b, tab, r["left"].as_f64().unwrap_or(0.0), r["bottom"].as_f64().unwrap_or(0.0), false);
            }
        }
        "pw:blur" => blur_later(b, 1500),
        "card:focus" | "addr:focus" => {
            let r = a.first().cloned().unwrap_or(Value::Null);
            if b.borrow().active != tab || !r.is_object() || !b.borrow().x.vault.unlocked() || !enabled(b) {
                return true;
            }
            let card = ch == "card:focus";
            let items = if card { b.borrow().x.vault.list_cards() } else { b.borrow().x.vault.list_addresses() };
            if items.is_empty() {
                return true;
            }
            let pr = page_rect(b);
            let (px, py) = (pr.position.to_logical::<f64>(1.0).x, pr.position.to_logical::<f64>(1.0).y);
            let (w, _) = size(b);
            let x = (px + r["left"].as_f64().unwrap_or(0.0)).min(w - 310.0).max(0.0);
            let y = py + r["bottom"].as_f64().unwrap_or(0.0) + 4.0;
            let n = items.len();
            show_overlay(b, if card { "card" } else { "addr" }, json!({"items": items}), (x, y, 300.0, (n + 1) as f64 * 40.0 + 12.0));
        }
        _ => return false,
    }
    true
}

fn blur_later(b: &B, ms: u64) {
    let gen = {
        let mut br = b.borrow_mut();
        br.x.pw.blur_gen += 1;
        br.x.pw.blur_gen
    };
    let b2 = b.clone();
    glib::timeout_add_local_once(Duration::from_millis(ms), move || {
        if b2.borrow().x.pw.blur_gen == gen && mode_is(&b2, "fill") {
            hide_overlay(&b2, false);
        }
    });
}

fn captured(b: &B, tab: u32, page: &str, d: Value) {
    let Some(password) = d["password"].as_str().map(|s| s.to_string()) else { return };
    let in_private = s_bool(&b.borrow().settings, "passwords.inPrivate", true);
    if !enabled(b) || (is_private(b, tab) && !in_private) || password.is_empty() || password.len() > 1024 {
        return;
    }
    let Some(origin) = vault::origin_of(page).or_else(|| tab_origin(b, tab)) else { return };
    if debug() {
        eprintln!("pw: captured on {origin} ({})", d["why"].as_str().unwrap_or("?"));
    }
    if never(b, &origin) {
        return;
    }
    let username: String = d["username"].as_str().unwrap_or("").chars().take(512).collect();
    let (mut mode, mut existing) = ("save", None);
    if b.borrow().x.vault.unlocked() {
        let found = b.borrow().x.vault.find_by_origin(&origin).into_iter().find(|x| x["username"].as_str().unwrap_or("") == username);
        if let Some(ex) = found {
            let id = ex["id"].as_str().unwrap_or("").to_string();
            if b.borrow().x.vault.reveal(&id).as_deref() == Some(password.as_str()) {
                return; // already saved with this password
            }
            mode = "update";
            existing = Some(id);
        }
    }
    let host = host_of(&tab_url(b, tab).unwrap_or_default());
    let at = now_ms();
    b.borrow_mut().x.pw.pending = Some(Pending { origin, host, username, password, mode, existing, at, shown: false });
    let b2 = b.clone();
    glib::timeout_add_local_once(Duration::from_millis(2500), move || {
        let fresh = b2.borrow().x.pw.pending.as_ref().is_some_and(|p| now_ms() - p.at < 20000);
        if fresh {
            maybe_show_save(&b2);
        }
    });
    let b2 = b.clone();
    glib::timeout_add_local_once(Duration::from_secs(125), move || {
        let mut br = b2.borrow_mut();
        if br.x.pw.pending.as_ref().is_some_and(|p| p.at == at) {
            br.x.pw.pending = None;
        }
    });
}

/// The key button in the address bar: the list of this site's logins.
pub fn key_clicked(b: &B) {
    let tab = b.borrow().active;
    let (w, _) = size(b);
    b.borrow_mut().x.pw.suppress = 0;
    show_fill(b, tab, (w - 340.0).max(0.0), -6.0, true);
}

fn refill(b: &B) {
    let f = b.borrow().x.pw.field;
    match f {
        Some((tab, x, y)) => {
            hide_overlay(b, false);
            show_fill(b, tab, x, y - 4.0, false);
        }
        None => hide_overlay(b, false),
    }
}

fn status(b: &B, msg: &str) {
    flash_status(b, msg);
}

/// invoke: the overlay's pw:action / pw:popup-* / card:pick / addr:pick.
pub fn invoke(b: &B, ch: &str, a: &[Value]) -> Option<Value> {
    Some(match ch {
        "pw:popup-enter" => {
            b.borrow_mut().x.pw.blur_gen += 1;
            json!(true)
        }
        "pw:popup-leave" => {
            blur_later(b, 800);
            json!(true)
        }
        "card:pick" | "addr:pick" => {
            let id = arg_str(a, 0);
            let tab = b.borrow().active;
            let d = if ch == "card:pick" { b.borrow().x.vault.reveal_card(&id) } else { b.borrow().x.vault.reveal_address(&id) };
            if let Some(d) = d {
                if let Some(v) = view_for(b, &format!("tab:{tab}")) {
                    emit(&v, if ch == "card:pick" { "card:fill" } else { "addr:fill" }, json!([d]));
                }
            }
            hide_overlay(b, true);
            json!({"ok": true})
        }
        "pw:action" => action(b, a.first().cloned().unwrap_or(Value::Null)),
        _ => return None,
    })
}

fn err(m: &str) -> Value {
    json!({"error": m})
}

fn action(b: &B, a: Value) -> Value {
    let act = a["action"].as_str().unwrap_or("").to_string();
    let tab = b.borrow().active;
    match act.as_str() {
        "dismiss" => {
            b.borrow_mut().x.pw.pending = None;
            hide_overlay(b, true);
        }
        "never" => {
            let mut add: Vec<String> = vec![];
            if let Some(p) = &b.borrow().x.pw.pending {
                add.push(p.origin.clone());
            }
            if let Some(o) = tab_origin(b, tab) {
                add.push(o);
            }
            add.dedup();
            if !add.is_empty() {
                let mut list: Vec<Value> = b.borrow().settings["passwords"]["neverSave"].as_array().cloned().unwrap_or_default();
                for o in &add {
                    if !list.iter().any(|x| x.as_str() == Some(o)) {
                        list.push(json!(o));
                    }
                }
                data::apply_setting(b, "passwords.neverSave", Value::Array(list));
                status(b, &format!("Won't offer to save passwords on {}", host_of(&add[0])));
            }
            b.borrow_mut().x.pw.pending = None;
            hide_overlay(b, true);
        }
        "manage" => {
            hide_overlay(b, false);
            new_tab(b, Some("my://passwords"), false, false);
        }
        "unlockPrompt" => {
            let keep = s_bool(&b.borrow().settings, "passwords.remember", true);
            show(b, json!({"view": "unlock", "after": "fill", "keep": keep}));
        }
        "unlock" | "create" => {
            let master = a["master"].as_str().unwrap_or("").to_string();
            if act == "create" {
                if b.borrow().x.vault.exists() {
                    return err("A vault already exists.");
                }
                if master.is_empty() {
                    return err("Enter a password.");
                }
                if a["confirm"].as_str() != Some(master.as_str()) {
                    return err("The two passwords do not match.");
                }
                if let Err(e) = b.borrow_mut().x.vault.create(&master) {
                    return err(&e);
                }
            } else if !b.borrow_mut().x.vault.unlock(&master) {
                std::thread::sleep(Duration::from_millis(500));
                return err("Wrong master password.");
            }
            if act == "unlock" {
                if let Some(keep) = a["keep"].as_bool() {
                    if keep != s_bool(&b.borrow().settings, "passwords.remember", true) {
                        data::apply_setting(b, "passwords.remember", json!(keep));
                    }
                }
            }
            vault::after_unlock(b);
            if a["after"].as_str() == Some("fill") {
                refill(b);
            } else {
                hide_overlay(b, true);
            }
        }
        "save" => {
            let Some(p) = b.borrow().x.pw.pending.clone() else { return err("Nothing to save.") };
            let master = a["master"].as_str().unwrap_or("").to_string();
            let (exists, unlocked) = {
                let br = b.borrow();
                (br.x.vault.exists(), br.x.vault.unlocked())
            };
            if !exists {
                if !master.is_empty() {
                    if a["confirm"].as_str() != Some(master.as_str()) {
                        return err("The two passwords do not match.");
                    }
                    if let Err(e) = b.borrow_mut().x.vault.create(&master) {
                        return err(&e);
                    }
                } else if !sync_ready(b) {
                    if let Err(e) = vault::create_device_vault(b) {
                        return err(&e);
                    }
                } else {
                    return err("Enter a master password.");
                }
            } else if !unlocked && !b.borrow_mut().x.vault.unlock(&master) {
                std::thread::sleep(Duration::from_millis(500));
                return err("Wrong master password.");
            }
            let r = b.borrow_mut().x.vault.upsert(&json!({"id": p.existing, "origin": p.origin, "username": p.username, "password": p.password}));
            if r.is_err() {
                return err("Could not save.");
            }
            vault::after_unlock(b);
            sync::sync_soon(b);
            b.borrow_mut().x.pw.pending = None;
            hide_overlay(b, true);
            status(b, "Password saved ✓");
        }
        "fill" => {
            if !b.borrow().x.vault.unlocked() {
                return err("Locked.");
            }
            let id = a["id"].as_str().unwrap_or("").to_string();
            let (e, pw) = {
                let br = b.borrow();
                (br.x.vault.get(&id), br.x.vault.reveal(&id))
            };
            let (Some(e), Some(pw)) = (e, pw) else { return err("This login belongs to another site.") };
            if e["origin"].as_str().map(|s| s.to_string()) != tab_origin(b, tab) {
                return err("This login belongs to another site.");
            }
            fill_tab(b, tab, &json!({"username": e["username"], "password": pw}));
            b.borrow_mut().x.pw.suppress = now_ms() + 1200;
            vault::touch(b);
            hide_overlay(b, true);
        }
        "deleteEntry" => {
            let id = a["id"].as_str().unwrap_or("").to_string();
            if !b.borrow().x.vault.unlocked() || id.is_empty() {
                return err("Locked.");
            }
            let _ = b.borrow_mut().x.vault.remove(&id);
            vault::touch(b);
            sync::sync_soon(b);
            refill(b);
        }
        _ => return err("unknown action"),
    }
    json!({"ok": true})
}
