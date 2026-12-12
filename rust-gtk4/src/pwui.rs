//! Saving and filling passwords on web pages: the login-form script (its own script world), the
//! "Save password?" bubble on the key in the address bar, the unlock prompt and the fill list under a field.
//! The rules follow main.js (pw:captured, pw:form, pw:focus, pw:action) so both builds behave the same.

use super::*;
use std::cell::Cell;

const WORLD: &str = "mbpw";
const LOGIN_JS: &str = include_str!("login.js");

pub struct Pending {
    tab: u32,
    origin: String,
    host: String,
    username: String,
    password: String,
    update: Option<String>,
    at: u64,
    shown: bool,
}

thread_local! {
    /// the fill list under a field (it does not take the keyboard), and its tab
    static FILL: RefCell<Option<(gtk::Popover, u32)>> = const { RefCell::new(None) };
    static FILL_HOVER: Cell<bool> = const { Cell::new(false) };
    static BLUR_GEN: Cell<u64> = const { Cell::new(0) };
    /// the last login field that had the focus: tab, point in the page (CSS px)
    static FIELD: RefCell<Option<(u32, f64, f64, f64)>> = const { RefCell::new(None) };
    /// tabs whose page has a login form, and pages where the unlock prompt was already offered
    static FORMS: RefCell<std::collections::HashSet<u32>> = RefCell::new(Default::default());
    static ASKED: RefCell<std::collections::HashSet<u32>> = RefCell::new(Default::default());
    /// a bubble on the key button is open (keeps the key visible)
    static BUBBLE: Cell<bool> = const { Cell::new(false) };
}

/// Add the login script and its message handler to a tab's content manager.
pub fn attach(hook: &Hook, owner: u32, ucm: &UserContentManager) {
    ucm.add_script(&UserScript::for_world(LOGIN_JS, UserContentInjectedFrames::TopFrame, UserScriptInjectionTime::End, WORLD, &[], &[]));
    ucm.register_script_message_handler("mbpw", Some(WORLD));
    // what is under the pointer for the right-click menu: kept at once, the menu is asked for right after
    ucm.register_script_message_handler("mbctx", Some(WORLD));
    ucm.connect_script_message_received(Some("mbctx"), |_, v| ctxmenu::note(&v.to_str()));
    let hook = hook.clone();
    let weak = ucm.downgrade();
    ucm.connect_script_message_received(Some("mbpw"), move |_, v| {
        let text = v.to_str().to_string();
        let b = hook.borrow().clone();
        let weak = weak.clone();
        if let Some(b) = b {
            glib::idle_add_local_once(move || {
                if let Some(ucm) = weak.upgrade() {
                    message(&b, owner, &ucm, &text);
                }
            });
        }
    });
}

/// Pages opened from a tab (window.open) share its content manager: find the tab that really sent this.
fn sender(b: &B, owner: u32, ucm: &UserContentManager, href: &str) -> Option<u32> {
    let br = b.borrow();
    let origin = vault::origin_of(href);
    let mine: Vec<&Tab> = br.tabs.iter().filter(|t| t.id == owner || t.view.user_content_manager().as_ref() == Some(ucm)).collect();
    let same: Vec<&&Tab> = mine.iter().filter(|t| vault::origin_of(&t.url) == origin).collect();
    same.iter().find(|t| t.id == br.active).or(same.first()).map(|t| t.id).or_else(|| mine.first().map(|t| t.id))
}

fn message(b: &B, owner: u32, ucm: &UserContentManager, text: &str) {
    let Ok(m) = serde_json::from_str::<Value>(text) else { return };
    let href = m["href"].as_str().unwrap_or("");
    let Some(tab) = sender(b, owner, ucm, href) else { return };
    let d = &m["d"];
    if std::env::var("MB_DEBUG").is_ok() {
        // never the password itself: Tomas pastes these logs
        let mut shown = m.clone();
        if let Some(p) = shown["d"]["password"].as_str().map(|p| p.chars().count()) {
            shown["d"]["password"] = json!(format!("<{p} chars>"));
        }
        eprintln!("pw msg tab {tab}: {shown}");
    }
    match m["ch"].as_str().unwrap_or("") {
        "captured" => captured(b, tab, href, d),
        "form" => form(b, tab, d.as_bool().unwrap_or(false)),
        "focus" => {
            let (x, y, w) = (d["left"].as_f64().unwrap_or(0.0), d["bottom"].as_f64().unwrap_or(0.0), d["width"].as_f64().unwrap_or(1.0));
            FIELD.with(|f| *f.borrow_mut() = Some((tab, x, y, w)));
            if is_active(b, tab) {
                show_fill(b, tab, false);
            }
        }
        "blur" => blur(),
        "card" | "addr" => {
            let (x, y, w) = (d["left"].as_f64().unwrap_or(0.0), d["bottom"].as_f64().unwrap_or(0.0), d["width"].as_f64().unwrap_or(1.0));
            if is_active(b, tab) {
                show_cards(b, tab, m["ch"] == "card", x, y, w);
            }
        }
        _ => {}
    }
}

fn is_active(b: &B, tab: u32) -> bool {
    let br = b.borrow();
    br.wins.iter().any(|w| w.active == tab)
}

fn enabled(b: &B) -> bool {
    s_bool(&b.borrow().settings, "passwords.enabled", true)
}

fn tab_origin(b: &B, tab: u32) -> Option<String> {
    b.borrow().tabs.iter().find(|t| t.id == tab).and_then(|t| vault::origin_of(&t.url))
}

/// "Never for this site": a host, an origin or an address; a site and its subdomains match.
fn never(b: &B, origin: &str) -> bool {
    let host = vault::origin_of(origin).map(|o| o.split("://").nth(1).unwrap_or("").split(':').next().unwrap_or("").to_string()).unwrap_or_default();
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

/// A page was left: forget its form, close what belonged to it.
pub fn page_changed(b: &B, tab: u32) {
    FORMS.with(|f| f.borrow_mut().remove(&tab));
    ASKED.with(|f| f.borrow_mut().remove(&tab));
    if FILL.with(|f| f.borrow().as_ref().is_some_and(|x| x.1 == tab)) {
        close_fill();
    }
    let _ = b;
}

pub fn tab_closed(tab: u32) {
    FORMS.with(|f| f.borrow_mut().remove(&tab));
    ASKED.with(|f| f.borrow_mut().remove(&tab));
}

// ---------------------------------------------------------------- the key in the address bar

/// Shown on web pages with a login form or saved logins, as in the Electron build.
pub fn update_key(b: &B, key: &gtk::Button, view: &WebView) {
    let br = b.borrow();
    let Some(t) = br.tabs.iter().find(|t| &t.view == view) else { return };
    let on = s_bool(&br.settings, "appearance.toolbar.key", true) && is_web(&t.url);
    let origin = vault::origin_of(&t.url);
    let vt = &br.x.vault;
    let saved = vt.unlocked() && origin.as_ref().is_some_and(|o| !vt.find_by_origin(o).is_empty());
    let form = FORMS.with(|f| f.borrow().contains(&t.id));
    let show = on && (saved || (form && enabled(b)) || BUBBLE.with(|x| x.get()));
    key.set_visible(show);
    if saved {
        key.add_css_class("mb-on");
    } else {
        key.remove_css_class("mb-on");
    }
    key.set_tooltip_text(Some(if vt.exists() && !vt.unlocked() { "Saved logins (locked)" } else { "Saved logins for this site" }));
}

fn key_button(b: &B, tab: u32) -> Option<gtk::Widget> {
    let ui = tab_ui(b, tab)?;
    let k = named_button(ui.urlbox.upcast_ref(), "url-key");
    match k {
        Some(k) => {
            BUBBLE.with(|x| x.set(true));
            k.set_visible(true);
            Some(k.upcast())
        }
        None => Some(ui.urlbox.clone().upcast()),
    }
}

pub fn key_clicked(b: &B) {
    let (tab, url) = {
        let br = b.borrow();
        match br.tabs.iter().find(|t| t.id == br.active) {
            Some(t) => (t.id, t.url.clone()),
            None => return,
        }
    };
    if !is_web(&url) {
        open_page(b, "my://passwords");
        return;
    }
    vault::auto_unlock(b);
    show_fill(b, tab, true);
}

// ---------------------------------------------------------------- saving

fn captured(b: &B, tab: u32, href: &str, d: &Value) {
    let pw = d["password"].as_str().unwrap_or("").to_string();
    let private = b.borrow().tabs.iter().find(|t| t.id == tab).is_some_and(|t| t.private);
    if !enabled(b) || (private && !s_bool(&b.borrow().settings, "passwords.inPrivate", true)) || pw.is_empty() || pw.chars().count() > 1024 {
        return;
    }
    let Some(origin) = vault::origin_of(href) else { return };
    if never(b, &origin) {
        return;
    }
    let username: String = d["username"].as_str().unwrap_or("").chars().take(512).collect();
    let mut update = None;
    {
        let br = b.borrow();
        let vt = &br.x.vault;
        if vt.unlocked() {
            if let Some(ex) = vt.find_by_origin(&origin).into_iter().find(|x| x["username"].as_str() == Some(&username)) {
                let id = ex["id"].as_str().unwrap_or("").to_string();
                if vt.reveal(&id).as_deref() == Some(pw.as_str()) {
                    return; // already saved with this password
                }
                update = Some(id);
            }
        }
    }
    let at = now_ms();
    let host = vault::host_of_origin(&origin);
    b.borrow_mut().x.pw_pending = Some(Pending { tab, origin, host, username, password: pw, update, at, shown: false });
    // wait for the page to move on, then ask
    let b2 = b.clone();
    glib::timeout_add_local_once(Duration::from_millis(2500), move || {
        let ok = b2.borrow().x.pw_pending.as_ref().is_some_and(|p| p.at == at && !p.shown);
        if ok {
            show_save(&b2);
        }
    });
    let b3 = b.clone();
    glib::timeout_add_local_once(Duration::from_secs(120), move || {
        let mut br = b3.borrow_mut();
        if br.x.pw_pending.as_ref().is_some_and(|p| p.at == at) {
            br.x.pw_pending = None;
        }
    });
}

fn bubble(parent: &gtk::Widget) -> (gtk::Popover, gtk::Box) {
    let pop = gtk::Popover::new();
    pop.add_css_class("mb-pw");
    pop.set_position(gtk::PositionType::Bottom);
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 8);
    bx.set_margin_top(10);
    bx.set_margin_bottom(10);
    bx.set_margin_start(12);
    bx.set_margin_end(12);
    bx.set_width_request(300);
    pop.set_child(Some(&bx));
    pop.set_parent(parent);
    pop.connect_closed(|p| {
        BUBBLE.with(|x| x.set(false));
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    (pop, bx)
}

fn heading(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("heading");
    l.set_xalign(0.0);
    l.set_wrap(true);
    l.set_max_width_chars(36);
    l
}

fn note(text: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("dim-label");
    l.set_xalign(0.0);
    l.set_wrap(true);
    l.set_max_width_chars(40);
    l
}

fn pw_entry(placeholder: &str) -> gtk::PasswordEntry {
    let e = gtk::PasswordEntry::new();
    e.set_show_peek_icon(true);
    e.set_placeholder_text(Some(placeholder));
    e
}

fn error_label() -> gtk::Label {
    let l = gtk::Label::new(None);
    l.add_css_class("error");
    l.set_xalign(0.0);
    l.set_wrap(true);
    l.set_visible(false);
    l
}

fn show_err(l: &gtk::Label, t: &str) {
    l.set_text(t);
    l.set_visible(!t.is_empty());
}

fn button_row(buttons: &[&gtk::Button]) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.set_halign(gtk::Align::End);
    row.set_margin_top(4);
    for x in buttons {
        row.append(*x);
    }
    row
}

fn sync_ready(b: &B) -> bool {
    let st = &b.borrow().settings;
    !s_str(st, "sync.server").is_empty() && !s_str(st, "sync.token").is_empty()
}

/// "Save password for example.com?" on the key in the address bar.
fn show_save(b: &B) {
    let Some((tab, host, username, password, update)) = ({
        let mut br = b.borrow_mut();
        br.x.pw_pending.as_mut().map(|p| {
            p.shown = true;
            (p.tab, p.host.clone(), p.username.clone(), p.password.clone(), p.update.is_some())
        })
    }) else {
        return;
    };
    let (exists, unlocked) = {
        let br = b.borrow();
        (br.x.vault.exists(), br.x.vault.unlocked())
    };
    let needs_create = !exists && sync_ready(b);
    let needs_unlock = exists && !unlocked;
    let Some(parent) = key_button(b, tab) else { return };
    let (pop, bx) = bubble(&parent);
    bx.append(&heading(&format!("{} password for {host}?", if update { "Update" } else { "Save" })));
    let user = gtk::Entry::new();
    user.set_text(&username);
    user.set_placeholder_text(Some("Username"));
    bx.append(&user);
    let pass = pw_entry("Password");
    pass.set_text(&password);
    bx.append(&pass);
    let master = pw_entry(if needs_create { "Choose a master password" } else { "Master password" });
    let confirm = pw_entry("Type it again");
    if needs_create {
        bx.append(&note("Your passwords sync with your server, so they are locked with a master password you type on each device once."));
        bx.append(&master);
        bx.append(&confirm);
    } else if needs_unlock {
        bx.append(&note("Type your master password to unlock your saved passwords."));
        bx.append(&master);
    }
    let errl = error_label();
    bx.append(&errl);
    let never_b = gtk::Button::with_label("Never for this site");
    never_b.add_css_class("flat");
    let later = gtk::Button::with_label("Not now");
    let save = gtk::Button::with_label(if update { "Update" } else { "Save" });
    save.add_css_class("suggested-action");
    bx.append(&button_row(&[&never_b, &later, &save]));
    {
        let (b, pop) = (b.clone(), pop.clone());
        never_b.connect_clicked(move |_| {
            let p = b.borrow_mut().x.pw_pending.take();
            let mut add: Vec<String> = vec![];
            if let Some(p) = &p {
                add.push(p.origin.clone());
            }
            if let Some(o) = tab_origin(&b, tab) {
                add.push(o);
            }
            let mut list = b.borrow().settings["passwords"]["neverSave"].as_array().cloned().unwrap_or_default();
            for o in &add {
                if !list.iter().any(|x| x.as_str() == Some(o)) {
                    list.push(json!(o));
                }
            }
            data::apply_setting(&b, "passwords.neverSave", Value::Array(list));
            pop.popdown();
            if let Some(o) = add.first() {
                toast(&b, &format!("Won't offer to save passwords on {}", vault::host_of_origin(o)));
            }
        });
    }
    {
        let (b, pop) = (b.clone(), pop.clone());
        later.connect_clicked(move |_| {
            b.borrow_mut().x.pw_pending = None;
            pop.popdown();
        });
    }
    let do_save = {
        let (b, pop) = (b.clone(), pop.clone());
        let (user, pass, master, confirm, errl) = (user.clone(), pass.clone(), master.clone(), confirm.clone(), errl.clone());
        Rc::new(move || {
            let Some((origin, upd)) = b.borrow().x.pw_pending.as_ref().map(|p| (p.origin.clone(), p.update.clone())) else {
                pop.popdown();
                return;
            };
            let m = master.text().to_string();
            let (exists, unlocked) = {
                let br = b.borrow();
                (br.x.vault.exists(), br.x.vault.unlocked())
            };
            if !exists {
                if !m.is_empty() {
                    if m != confirm.text().as_str() {
                        return show_err(&errl, "The two passwords do not match.");
                    }
                    if let Err(e) = b.borrow_mut().x.vault.create(&m) {
                        return show_err(&errl, &e);
                    }
                } else if !sync_ready(&b) {
                    // only on this computer: no password needed
                    if let Err(e) = vault::create_device_vault(&b) {
                        return show_err(&errl, &e);
                    }
                } else {
                    return show_err(&errl, "Enter a master password.");
                }
            } else if !unlocked && !b.borrow_mut().x.vault.unlock(&m) {
                return show_err(&errl, "Wrong master password.");
            }
            let pw = pass.text().to_string();
            if pw.is_empty() {
                return show_err(&errl, "The password is empty.");
            }
            let r = b.borrow_mut().x.vault.upsert(&json!({"id": upd, "origin": origin, "username": user.text().as_str(), "password": pw}));
            if r.is_err() {
                return show_err(&errl, "Could not save.");
            }
            vault::after_unlock(&b);
            sync::sync_soon(&b);
            b.borrow_mut().x.pw_pending = None;
            pop.popdown();
            toast(&b, "Password saved ✓");
            push(&b);
        })
    };
    {
        let f = do_save.clone();
        save.connect_clicked(move |_| f());
    }
    for e in [master.upcast_ref::<gtk::Widget>(), confirm.upcast_ref(), pass.upcast_ref()] {
        let f = do_save.clone();
        if let Some(pe) = e.downcast_ref::<gtk::PasswordEntry>() {
            pe.connect_activate(move |_| f());
        }
    }
    pop.popup();
    if needs_create || needs_unlock {
        master.grab_focus();
    } else {
        save.grab_focus();
    }
}

// ---------------------------------------------------------------- unlocking

fn form(b: &B, tab: u32, has: bool) {
    let was = FORMS.with(|f| {
        let mut f = f.borrow_mut();
        let was = f.contains(&tab);
        if has {
            f.insert(tab);
        } else {
            f.remove(&tab);
        }
        was
    });
    if was == has {
        return;
    }
    push(b);
    let private = b.borrow().tabs.iter().find(|t| t.id == tab).is_some_and(|t| t.private);
    if has && is_active(b, tab) && enabled(b) && !private {
        vault::auto_unlock(b);
        let (exists, unlocked, device) = {
            let br = b.borrow();
            (br.x.vault.exists(), br.x.vault.unlocked(), br.x.vault.is_device())
        };
        // a login form and a locked vault: offer to unlock it, once per page
        if exists && !unlocked && !device && !ASKED.with(|a| a.borrow().contains(&tab)) {
            ASKED.with(|a| a.borrow_mut().insert(tab));
            show_unlock(b, tab);
        }
    }
}

fn show_unlock(b: &B, tab: u32) {
    let Some(parent) = key_button(b, tab) else { return };
    let (pop, bx) = bubble(&parent);
    bx.append(&heading("Unlock saved passwords"));
    bx.append(&note("Type your master password to fill logins on this site."));
    let master = pw_entry("Master password");
    bx.append(&master);
    let keep = gtk::CheckButton::with_label("Keep unlocked on this computer");
    keep.set_active(s_bool(&b.borrow().settings, "passwords.remember", true));
    bx.append(&keep);
    let errl = error_label();
    bx.append(&errl);
    let later = gtk::Button::with_label("Not now");
    let go = gtk::Button::with_label("Unlock");
    go.add_css_class("suggested-action");
    bx.append(&button_row(&[&later, &go]));
    {
        let pop = pop.clone();
        later.connect_clicked(move |_| pop.popdown());
    }
    let unlock = {
        let (b, pop, master, keep, errl) = (b.clone(), pop.clone(), master.clone(), keep.clone(), errl.clone());
        Rc::new(move || {
            if !b.borrow_mut().x.vault.unlock(master.text().as_str()) {
                master.set_text("");
                return show_err(&errl, "Wrong master password.");
            }
            let k = keep.is_active();
            if k != s_bool(&b.borrow().settings, "passwords.remember", true) {
                data::apply_setting(&b, "passwords.remember", json!(k));
                if !k {
                    let _ = std::fs::remove_file(b.borrow().data.join("vault-remember.key.plain"));
                }
            }
            vault::after_unlock(&b);
            pop.popdown();
            push(&b);
            // the vault may have waited for this to finish a sync
            sync::sync_soon(&b);
            let b2 = b.clone();
            glib::idle_add_local_once(move || {
                if FIELD.with(|f| f.borrow().is_some_and(|f| f.0 == tab)) {
                    show_fill(&b2, tab, false);
                }
            });
        })
    };
    {
        let f = unlock.clone();
        go.connect_clicked(move |_| f());
    }
    {
        let f = unlock.clone();
        master.connect_activate(move |_| f());
    }
    pop.popup();
    master.grab_focus();
}

// ---------------------------------------------------------------- filling

fn close_fill() {
    if let Some((p, _)) = FILL.with(|f| f.borrow_mut().take()) {
        p.popdown();
    }
    FILL_HOVER.with(|h| h.set(false));
}

fn blur() {
    let g = BLUR_GEN.with(|g| {
        g.set(g.get() + 1);
        g.get()
    });
    glib::timeout_add_local_once(Duration::from_millis(1500), move || {
        if BLUR_GEN.with(|x| x.get()) == g && !FILL_HOVER.with(|h| h.get()) {
            close_fill();
        }
    });
}

/// Where a point of the page (CSS px) is in the window's content overlay.
fn page_point(b: &B, tab: u32, x: f64, y: f64, w: f64) -> Option<(gtk::Overlay, f64, f64, f64)> {
    let (view, ui) = {
        let br = b.borrow();
        let t = br.tabs.iter().find(|t| t.id == tab)?;
        (t.view.clone(), win_ui(&br, t.win)?)
    };
    let z = view.zoom_level();
    let p = view.compute_point(&ui.over, &gtk::graphene::Point::new((x * z) as f32, (y * z) as f32))?;
    Some((ui.over.clone(), p.x() as f64, p.y() as f64 + 4.0, (w * z).max(1.0)))
}

/// A list under the field that does not take the keyboard from the page.
fn field_list(b: &B, tab: u32, x: f64, y: f64, w: f64) -> Option<(gtk::Popover, gtk::Box)> {
    close_fill();
    let (over, px, py, pw) = page_point(b, tab, x, y, w)?;
    let pop = gtk::Popover::new();
    pop.set_autohide(false);
    pop.set_has_arrow(false);
    pop.set_can_focus(false);
    pop.add_css_class("mb-menu");
    pop.add_css_class("mb-fill");
    pop.set_position(gtk::PositionType::Bottom);
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bx.set_width_request(260);
    pop.set_child(Some(&bx));
    pop.set_parent(&over);
    pop.set_pointing_to(Some(&gdk::Rectangle::new(px as i32, py as i32, pw as i32, 1)));
    let m = gtk::EventControllerMotion::new();
    m.connect_enter(|_, _, _| FILL_HOVER.with(|h| h.set(true)));
    m.connect_leave(|_| {
        FILL_HOVER.with(|h| h.set(false));
        blur();
    });
    pop.add_controller(m);
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    FILL.with(|f| *f.borrow_mut() = Some((pop.clone(), tab)));
    Some((pop, bx))
}

fn row_button(top: &str, sub: &str) -> gtk::Button {
    let v = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let l = gtk::Label::new(Some(top));
    l.set_xalign(0.0);
    l.set_ellipsize(pango::EllipsizeMode::End);
    v.append(&l);
    if !sub.is_empty() {
        let s = gtk::Label::new(Some(sub));
        s.add_css_class("dim-label");
        s.add_css_class("caption");
        s.set_xalign(0.0);
        s.set_ellipsize(pango::EllipsizeMode::End);
        v.append(&s);
    }
    let btn = gtk::Button::new();
    btn.set_child(Some(&v));
    btn.add_css_class("flat");
    btn.set_can_focus(false);
    btn
}

fn run_world(b: &B, tab: u32, js: &str) {
    if let Some(v) = tab_view(b, tab) {
        v.evaluate_javascript(js, Some(WORLD), None, None::<&gio::Cancellable>, |_| {});
    }
}

fn fill(b: &B, tab: u32, id: &str) {
    let Some(origin) = tab_origin(b, tab) else { return };
    let d = {
        let br = b.borrow();
        let vt = &br.x.vault;
        let ok = vt.find_by_origin(&origin).iter().any(|e| e["id"].as_str() == Some(id));
        match (ok, vt.get(id), vt.reveal(id)) {
            (true, Some(e), Some(pw)) => Some(json!({"username": e["username"], "password": pw})),
            _ => None,
        }
    };
    let Some(d) = d else {
        toast(b, "This login belongs to another site.");
        return;
    };
    b.borrow_mut().x.pw_suppress = now_ms() + 1200;
    run_world(b, tab, &format!("window.__mbpw&&window.__mbpw.fill({d})"));
    vault::touch(b);
}

/// The saved logins for this site: under the field, or (`forced`, from the key button) under the address bar.
fn show_fill(b: &B, tab: u32, forced: bool) {
    if !forced && now_ms() < b.borrow().x.pw_suppress {
        return;
    }
    if !forced && !enabled(b) {
        return;
    }
    let Some(origin) = tab_origin(b, tab) else { return };
    let (exists, unlocked, device) = {
        let br = b.borrow();
        (br.x.vault.exists(), br.x.vault.unlocked(), br.x.vault.is_device())
    };
    if !forced {
        if !exists {
            return;
        }
        if !unlocked {
            if !device && !ASKED.with(|a| a.borrow().contains(&tab)) {
                ASKED.with(|a| a.borrow_mut().insert(tab));
                show_unlock(b, tab);
            }
            return;
        }
    }
    let items = if unlocked { b.borrow().x.vault.find_by_origin(&origin) } else { vec![] };
    if !forced {
        if items.is_empty() {
            close_fill();
            return;
        }
        // one login for this site: fill it straight away
        if items.len() == 1 {
            b.borrow_mut().x.pw_suppress = now_ms() + 3000;
            let id = items[0]["id"].as_str().unwrap_or("").to_string();
            fill(b, tab, &id);
            return;
        }
        let Some((x, y, w)) = FIELD.with(|f| f.borrow().filter(|f| f.0 == tab).map(|f| (f.1, f.2, f.3))) else { return };
        let Some((pop, bx)) = field_list(b, tab, x, y, w) else { return };
        add_login_rows(b, tab, &pop, &bx, &items);
        pop.popup();
        return;
    }
    // from the key button
    close_fill();
    let Some(parent) = key_button(b, tab) else { return };
    let (pop, bx) = bubble(&parent);
    bx.set_margin_start(4);
    bx.set_margin_end(4);
    let host = vault::host_of_origin(&origin);
    if exists && !unlocked {
        bx.append(&heading("Saved logins are locked"));
        let go = gtk::Button::with_label("Unlock…");
        go.add_css_class("suggested-action");
        let (b2, p2) = (b.clone(), pop.clone());
        go.connect_clicked(move |_| {
            p2.popdown();
            let b3 = b2.clone();
            glib::idle_add_local_once(move || show_unlock(&b3, tab));
        });
        bx.append(&button_row(&[&go]));
    } else if items.is_empty() {
        bx.append(&heading(&format!("No saved logins for {host}")));
        bx.append(&note("Sign in on this site and the browser offers to save the password."));
    } else {
        bx.append(&heading(&format!("Saved logins for {host}")));
        add_login_rows(b, tab, &pop, &bx, &items);
    }
    let manage = gtk::Button::with_label("Manage passwords");
    manage.add_css_class("flat");
    let (b2, p2) = (b.clone(), pop.clone());
    manage.connect_clicked(move |_| {
        p2.popdown();
        open_page(&b2, "my://passwords");
    });
    bx.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    bx.append(&manage);
    pop.popup();
}

fn add_login_rows(b: &B, tab: u32, pop: &gtk::Popover, bx: &gtk::Box, items: &[Value]) {
    for e in items {
        let user = e["username"].as_str().filter(|s| !s.is_empty()).unwrap_or("(no username)");
        let name = e["name"].as_str().unwrap_or("");
        let btn = row_button(user, name);
        let id = e["id"].as_str().unwrap_or("").to_string();
        let (b2, p2) = (b.clone(), pop.clone());
        btn.connect_clicked(move |_| {
            p2.popdown();
            FILL.with(|f| f.borrow_mut().take());
            fill(&b2, tab, &id);
        });
        bx.append(&btn);
    }
}

/// Payment cards / addresses from the vault for a card or address field.
fn show_cards(b: &B, tab: u32, card: bool, x: f64, y: f64, w: f64) {
    if !enabled(b) || !b.borrow().x.vault.unlocked() {
        return;
    }
    let items = if card { b.borrow().x.vault.list_cards() } else { b.borrow().x.vault.list_addresses() };
    if items.is_empty() {
        return;
    }
    let Some((pop, bx)) = field_list(b, tab, x, y, w) else { return };
    for e in items {
        let (top, sub) = if card {
            (e["name"].as_str().unwrap_or("").to_string(), format!("···· {}  {}", e["lastFour"].as_str().unwrap_or(""), e["expiry"].as_str().unwrap_or("")))
        } else {
            (e["name"].as_str().unwrap_or("").to_string(), [e["fullName"].as_str().unwrap_or(""), e["city"].as_str().unwrap_or("")].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(", "))
        };
        let btn = row_button(&top, &sub);
        let id = e["id"].as_str().unwrap_or("").to_string();
        let (b2, p2) = (b.clone(), pop.clone());
        btn.connect_clicked(move |_| {
            p2.popdown();
            FILL.with(|f| f.borrow_mut().take());
            let d = if card { b2.borrow().x.vault.reveal_card(&id) } else { b2.borrow().x.vault.reveal_address(&id) };
            if let Some(d) = d {
                run_world(&b2, tab, &format!("window.__mbpw&&window.__mbpw.{}({d})", if card { "card" } else { "addr" }));
            }
        });
        bx.append(&btn);
    }
    pop.popup();
}
