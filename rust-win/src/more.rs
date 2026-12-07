//! The rest of the toolbar and tab strip, as in the Electron and GTK4 builds: the per-site shield, site
//! information, the search-engine menu, the address bar's menu, the All Tabs list, the new-tab button's
//! menu, Ctrl+wheel zoom, the downloads menu, What's new.

use super::*;

/// Channels these parts send (no answer). Returns true when handled.
pub fn send(b: &B, ch: &str, a: &[Value]) -> bool {
    match ch {
        "shield:toggle" => extra::toggle_site_blocking(b),
        "shield:allowHost" => {
            let host = arg_str(a, 0).to_lowercase();
            if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
                return true;
            }
            let mut list: Vec<Value> = b.borrow().settings["privacy"]["allowHosts"].as_array().cloned().unwrap_or_default();
            if !list.iter().any(|x| x.as_str() == Some(&host)) {
                list.push(json!(host));
            }
            data::apply_setting(b, "privacy.allowHosts", Value::Array(list));
            hide_overlay(b, false);
            extra::reload_with_blocker(b);
        }
        "security:show" => {
            if b.borrow().mode.as_deref() == Some("security") {
                hide_overlay(b, true);
            } else {
                let (w, h) = size(b);
                let info = security_info(b);
                show_overlay(b, "security", info, (70.0, TAB_H + TOOL_H, 400f64.min(w - 90.0), 560f64.min((h - 90.0).max(380.0))));
            }
        }
        "engine:menu" => engine_menu(b),
        "url:menu" => url_menu(b, a.first().and_then(|v| v.as_bool()).unwrap_or(false)),
        "tablist:show" => {
            if b.borrow().mode.as_deref() == Some("tablist") {
                hide_overlay(b, true);
            } else {
                let (w, h) = size(b);
                let lw = 420f64.min(w - 16.0);
                let d = tablist_data(b);
                show_overlay(b, "tablist", d, (w - lw - 8.0, TAB_H, lw, 540f64.min((h - 90.0).max(160.0))));
                sync::refresh_remote_tabs(b);
            }
        }
        "tablist:switch" => {
            if let Some(id) = a.first().and_then(|v| v.as_u64()) {
                hide_overlay(b, false);
                switch_tab(b, id as u32);
            }
        }
        "tablist:close" => {
            if let Some(id) = a.first().and_then(|v| v.as_u64()) {
                close_tab(b, id as u32);
                refresh_tablist(b);
            }
        }
        "tablist:open" => {
            let u = arg_str(a, 0);
            if is_web(&u) {
                hide_overlay(b, false);
                new_tab(b, Some(&u), false, false);
            }
        }
        "tablist:reopen" => {
            let idx = a.first().and_then(|v| v.as_u64()).unwrap_or(u64::MAX) as usize;
            let u = {
                let mut br = b.borrow_mut();
                if idx < br.closed.len() { Some(br.closed.remove(idx)) } else { None }
            };
            hide_overlay(b, false);
            if let Some(u) = u {
                new_tab(b, Some(&u), false, false);
            }
        }
        "tab:newtab-menu" => {
            popup(b, &[("New tab", "newtab".into()), ("New private tab", "privatetab".into()), ("", "-".into()), ("Reopen closed tab", "reopen".into())]);
        }
        "zoom:ctrl-wheel" => {
            let d = a.first().and_then(|v| v.as_i64()).unwrap_or(0);
            if d != 0 {
                zoom(b, if d > 0 { 1 } else { -1 });
            }
        }
        "downloads:ctxmenu" => {
            let id = a.first().and_then(|v| v.as_u64()).unwrap_or(0);
            let st = b.borrow().downloads.iter().find(|d| d["id"].as_u64() == Some(id)).map(|d| d["state"].as_str().unwrap_or("").to_string());
            let Some(st) = st else { return true };
            let f = |x: &str| format!("dl:{id}:{x}");
            let mut items: Vec<(&str, String)> = vec![];
            if st == "completed" {
                items.push(("Open", f("open")));
                items.push(("Show in folder", f("show")));
            }
            items.push(("Copy download link", f("copyUrl")));
            items.push(("", "-".into()));
            items.push(("Remove from list", f("remove")));
            popup(b, &items);
        }
        _ => return false,
    }
    true
}

pub fn invoke(b: &B, ch: &str, _a: &[Value]) -> Option<Value> {
    Some(match ch {
        "app:changelog" => serde_json::from_str(include_str!("../changelog.json")).unwrap_or(json!([])),
        "app:newProfileWizard" => {
            new_tab(b, Some("my://addprofile"), false, false);
            json!(true)
        }
        _ => return None,
    })
}

/// Menu items of this file (ids "dl:<id>:<what>", "engine:<id>", "url:<what>").
pub fn menu_cmd(b: &B, id: &str) -> bool {
    if main_cmd(b, id) {
        return true;
    }
    if let Some(rest) = id.strip_prefix("dl:") {
        let (n, what) = rest.split_once(':').unwrap_or(("", ""));
        let n: u64 = n.parse().unwrap_or(0);
        if what == "copyUrl" {
            let u = b.borrow().downloads.iter().find(|d| d["id"].as_u64() == Some(n)).and_then(|d| d["url"].as_str().map(String::from));
            if let Some(u) = u {
                set_clipboard(&u);
            }
        } else {
            let _ = invoke_main(b, "downloads:action", &[json!(n), json!(what)]);
        }
        return true;
    }
    if let Some(e) = id.strip_prefix("engine:") {
        if e == "manage" {
            new_tab(b, Some("my://settings#search"), false, false);
        } else if s_bool(&b.borrow().settings, "search.rememberSwitched", false) {
            data::apply_setting(b, "search.default", json!(e));
            b.borrow_mut().x.engine_temp = None;
        } else {
            let def = s_str(&b.borrow().settings, "search.default");
            b.borrow_mut().x.engine_temp = if e == def { None } else { Some(e.to_string()) };
        }
        push(b);
        focus_url(b);
        return true;
    }
    if let Some(what) = id.strip_prefix("url:") {
        let tool = b.borrow().tool_v.clone();
        match what {
            "cut" | "copy" | "selectAll" => {
                let cmd = if what == "selectAll" { "selectAll" } else { what };
                tool.run_js(&format!("(function(){{var u=document.getElementById('url');if(u){{u.focus();document.execCommand('{cmd}')}}}})()"));
                if what != "selectAll" {
                    // execCommand copy may be refused outside a key press: put the selection there ourselves
                    tool.run_js("(function(){var u=document.getElementById('url');if(u&&u.selectionStart!==u.selectionEnd)window.__mbpost({k:'s',ch:'clip:set',a:[u.value.slice(u.selectionStart,u.selectionEnd)]})})()");
                }
            }
            "paste" => {
                let t = get_clipboard();
                tool.run_js(&format!("(function(){{var u=document.getElementById('url');if(u){{u.focus();u.setRangeText({},u.selectionStart,u.selectionEnd,'end');u.dispatchEvent(new Event('input',{{bubbles:true}}))}}}})()", json!(t)));
            }
            "pastego" => {
                let t = get_clipboard();
                if !t.trim().is_empty() {
                    go_text(b, t.trim());
                }
            }
            _ => {}
        }
        return true;
    }
    false
}

fn invoke_main(b: &B, ch: &str, a: &[Value]) -> Value {
    crate::invoke_pub(b, ch, a)
}

pub fn set_clipboard(t: &str) {
    if let Ok(mut c) = arboard::Clipboard::new() {
        let _ = c.set_text(t.to_string());
    }
}

pub fn get_clipboard() -> String {
    arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok()).unwrap_or_default()
}

fn engine_menu(b: &B) {
    let (engines, cur, remember) = {
        let br = b.borrow();
        let def = br.x.engine_temp.clone().unwrap_or_else(|| s_str(&br.settings, "search.default"));
        (br.settings["search"]["engines"].as_array().cloned().unwrap_or_default(), def, s_bool(&br.settings, "search.rememberSwitched", false))
    };
    let labels: Vec<(String, String)> = engines
        .iter()
        .map(|e| {
            let id = e["id"].as_str().unwrap_or("");
            let nick = e["nick"].as_str().filter(|n| !n.is_empty()).map(|n| format!("   ({n})")).unwrap_or_default();
            (format!("{}{}{nick}", if id == cur { "\u{25cf}  " } else { "      " }, e["name"].as_str().unwrap_or(id)), format!("engine:{id}"))
        })
        .collect();
    let head = if remember { "Search with… (becomes the default)" } else { "Search with… (this search only)" };
    let mut items: Vec<(&str, String)> = vec![(head, "-none".into()), ("", "-".into())];
    for (l, id) in &labels {
        items.push((l.as_str(), id.clone()));
    }
    items.push(("", "-".into()));
    items.push(("Manage search engines…", "engine:manage".into()));
    popup(b, &items);
}

fn url_menu(b: &B, has_sel: bool) {
    let clip = !get_clipboard().trim().is_empty();
    let mut items: Vec<(&str, String)> = vec![];
    if has_sel {
        items.push(("Cut", "url:cut".into()));
        items.push(("Copy", "url:copy".into()));
    }
    if clip {
        items.push(("Paste", "url:paste".into()));
        items.push(("Paste and Go", "url:pastego".into()));
    }
    if !items.is_empty() {
        items.push(("", "-".into()));
    }
    items.push(("Select All", "url:selectAll".into()));
    popup(b, &items);
}

fn security_info(b: &B) -> Value {
    let br = b.borrow();
    let url = br.tabs.iter().find(|t| t.id == br.active).map(|t| t.url.clone()).unwrap_or_default();
    let host = host_of(&url);
    let level = if !is_web(&url) { "internal" } else if url.starts_with("https:") { "secure" } else { "insecure" };
    let site = extra::site_key(&url);
    json!({
        "url": url, "host": host, "level": level, "label": if level == "insecure" { "Not secure" } else { "" },
        "cert": Value::Null,
        "certException": false,
        "blocked": 0,
        "blockerOn": s_bool(&br.settings, "privacy.blockTrackers", true),
        "siteAllowed": !site.is_empty() && extra::site_allowed(&br.settings, &site),
        "blockedHosts": [],
    })
}

pub fn tablist_data(b: &B) -> Value {
    let br = b.borrow();
    let open: Vec<Value> = br
        .tabs
        .iter()
        .map(|t| {
            json!({"id": t.id, "title": if t.title.is_empty() { t.url.clone() } else { t.title.clone() }, "url": t.url, "favicon": favicon_of(&t.url),
                   "pinned": t.pinned, "active": t.id == br.active, "window": 0, "private": t.private})
        })
        .collect();
    let closed: Vec<Value> = br.closed.iter().enumerate().map(|(i, u)| json!({"idx": i, "title": u, "url": u})).rev().take(20).collect();
    let others: Vec<Value> = br.x.remote_tabs.as_array().cloned().unwrap_or_default().iter().filter_map(|d| {
        let tabs: Vec<Value> = d["tabs"].as_array().cloned().unwrap_or_default().into_iter().filter(|t| t["url"].as_str().is_some_and(is_web))
            .map(|t| json!({"title": t["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(t["url"].as_str().unwrap_or("")), "url": t["url"]})).collect();
        if tabs.is_empty() { None } else { Some(json!({"device": d["device"].as_str().unwrap_or("Other device"), "updated": d["updated"], "tabs": tabs})) }
    }).collect();
    json!({"open": open, "closed": closed, "others": others})
}

/// The All Tabs list is open: draw it again (a tab closed, other devices' tabs arrived).
pub fn refresh_tablist(b: &B) {
    if b.borrow().mode.as_deref() != Some("tablist") {
        return;
    }
    let ov = b.borrow().overlay_v.clone();
    emit(&ov, "tablist:data", json!([tablist_data(b)]));
}

// ---------------------------------------------------------------- the main menu (as in the Electron and Linux builds)

pub enum Mi {
    Item(String, String, Option<&'static str>, bool),
    Check(String, String, bool, bool),
    Sep,
    Sub(String, Vec<Mi>),
}

fn it(label: &str, id: &str, accel: Option<&'static str>) -> Mi {
    Mi::Item(label.to_string(), id.to_string(), accel, true)
}

fn build(items: &[Mi], add: &mut dyn FnMut(&dyn muda::IsMenuItem)) {
    use muda::{CheckMenuItem, MenuItem, PredefinedMenuItem, Submenu};
    for i in items {
        match i {
            Mi::Item(l, id, acc, en) => add(&MenuItem::with_id(id.clone(), l, *en, acc.and_then(|a| a.parse().ok()))),
            Mi::Check(l, id, on, en) => add(&CheckMenuItem::with_id(id.clone(), l, *en, *on, None)),
            Mi::Sep => add(&PredefinedMenuItem::separator()),
            Mi::Sub(l, sub) => {
                let s = Submenu::new(l, true);
                build(sub, &mut |x| {
                    let _ = s.append(x);
                });
                add(&s);
            }
        }
    }
}

pub fn popup_rich(b: &B, items: &[Mi]) {
    let m = muda::Menu::new();
    build(items, &mut |x| {
        let _ = m.append(x);
    });
    {
        let br = b.borrow();
        #[cfg(windows)]
        unsafe {
            use muda::ContextMenu;
            use tao::platform::windows::WindowExtWindows;
            m.show_context_menu_for_hwnd(br.win.hwnd() as isize, None);
        }
        #[cfg(target_os = "linux")]
        {
            use muda::ContextMenu;
            use tao::platform::unix::WindowExtUnix;
            m.show_context_menu_for_gtk_window(br.win.gtk_window().as_ref(), None);
        }
    }
    b.borrow_mut().menu = Some(m);
}

pub fn main_menu(b: &B) {
    let (url, zoom, blocker, allowed) = {
        let br = b.borrow();
        let t = br.tabs.iter().find(|t| t.id == br.active);
        let url = t.map(|t| t.url.clone()).unwrap_or_default();
        let site = extra::site_key(&url);
        (url, t.map_or(100, |t| (t.zoom * 100.0).round() as i64), s_bool(&br.settings, "privacy.blockTrackers", true), !site.is_empty() && extra::site_allowed(&br.settings, &site))
    };
    let web = is_web(&url);
    let ident = identity_for(b, &url);
    let mut idm = vec![];
    for (label, id) in IDENTITIES {
        idm.push(Mi::Check(label.to_string(), format!("ident:{}", id.unwrap_or("none")), ident.as_deref() == *id, web));
    }
    let items = vec![
        it("New Tab", "newtab", Some("Ctrl+T")),
        it("New Private Tab", "privatetab", Some("Ctrl+Shift+N")),
        Mi::Sep,
        it("History", "open:my://history", Some("Ctrl+H")),
        it("Bookmark Manager", "open:my://bookmarks", Some("Ctrl+Shift+O")),
        it("Downloads", "open:my://downloads", Some("Ctrl+J")),
        it("Password Manager", "open:my://passwords", None),
        it("Notes", "open:my://notes", None),
        Mi::Sep,
        it("Zoom In", "zoom:1", Some("Ctrl+=")),
        it("Zoom Out", "zoom:-1", Some("Ctrl+-")),
        it(&format!("Reset Zoom ({zoom}%)"), "zoom:0", Some("Ctrl+0")),
        Mi::Sep,
        it("Find in Page", "find", Some("Ctrl+F")),
        it("Print…", "print", Some("Ctrl+P")),
        Mi::Item("Translate Page".into(), "mm:translate".into(), None, web),
        Mi::Sep,
        Mi::Check("Block Trackers on This Site".into(), "mm:shield".into(), blocker && web && !allowed, web && blocker),
        Mi::Sub("Identify This Page As".into(), idm),
        Mi::Sep,
        Mi::Sub("More Tools".into(), vec![
            it("Start Page", "open:my://start", None),
            Mi::Item("Add Page to Speed Dial".into(), "mm:adddial".into(), None, web),
            it("Quick Commands", "mm:palette", Some("Ctrl+Shift+A")),
            Mi::Sep,
            it("Full Screen", "mm:full", Some("F11")),
            Mi::Item("View Page Source".into(), "mm:source".into(), Some("Ctrl+U"), web),
            it("Developer Tools", "devtools", Some("F12")),
            Mi::Sep,
            it("Profiles", "open:my://settings#profiles", None),
            it("Library", "open:my://library", None),
            it("Import Bookmarks and Passwords", "open:my://import", None),
            it("Server Admin", "open:my://settings#server", None),
            Mi::Sep,
            it("Sync Now", "sync:now", None),
            it("Lock Profile", "lock", Some("Ctrl+Shift+L")),
        ]),
        Mi::Sep,
        it("Settings", "open:my://settings", Some("Ctrl+,")),
        it("Appearance", "open:my://settings#appearance", None),
        Mi::Sep,
        it("Check for updates", "mm:updates", None),
        it("About mbrowser", "open:my://settings#about", None),
        it("Quit", "quit", None),
    ];
    popup_rich(b, &items);
}

/// Main-menu commands that have no other home ("mm:..." and "ident:...").
pub fn main_cmd(b: &B, id: &str) -> bool {
    if let Some(i) = id.strip_prefix("ident:") {
        let url = b.borrow().tabs.iter().find(|t| t.id == b.borrow().active).map(|t| t.url.clone()).unwrap_or_default();
        set_identity(b, &url, if i == "none" { None } else { Some(i) });
        return true;
    }
    let Some(c) = id.strip_prefix("mm:") else { return false };
    let url = b.borrow().tabs.iter().find(|t| t.id == b.borrow().active).map(|t| (t.url.clone(), t.title.clone()));
    match c {
        "translate" => {
            extra::send(b, "translate:page", &[], "");
        }
        "shield" => extra::toggle_site_blocking(b),
        "adddial" => {
            if let Some((u, t)) = url.filter(|x| is_web(&x.0)) {
                if data::add_speed_dial(b, &u, &t) {
                    flash_status(b, "Added to the speed dial");
                }
            }
        }
        "palette" => open_palette(b),
        "full" => key(b, "F11"),
        "source" => key(b, "c:u"),
        "updates" => {
            flash_status(b, "Checking for updates…");
            update::check(b);
        }
        _ => {}
    }
    true
}

// ---------------------------------------------------------------- "Identify this page as" (site-identity.json, this computer only)

const IDENTITIES: &[(&str, Option<&str>)] = &[("Browser setting (default)", None), ("Chrome", Some("chrome")), ("Firefox", Some("firefox")), ("Safari", Some("safari"))];

pub fn ua_of(id: &str) -> &'static str {
    match id {
        "firefox" => "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0",
        "safari" => "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15",
        _ => "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36",
    }
}

fn site(url: &str) -> String {
    host_of(url).split(':').next().unwrap_or("").to_lowercase()
}

fn ids(b: &B) -> Map<String, Value> {
    read_json(&b.borrow().data.join("site-identity.json")).and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// The identity remembered for this page's site.
pub fn identity_for(b: &B, url: &str) -> Option<String> {
    if !is_web(url) {
        return None;
    }
    let h = site(url);
    ids(b).get(&h).and_then(|v| v.as_str()).map(String::from)
}

/// Remember it, then give the open tabs of that site a view with the new identity (a view's user agent is fixed).
fn set_identity(b: &B, url: &str, id: Option<&str>) {
    let h = site(url);
    if h.is_empty() || !is_web(url) {
        return;
    }
    let mut m = ids(b);
    match id {
        Some(id) => {
            m.insert(h.clone(), json!(id));
        }
        None => {
            m.remove(&h);
        }
    }
    write_json(&b.borrow().data.join("site-identity.json"), &Value::Object(m));
    let tabs: Vec<u32> = b.borrow().tabs.iter().filter(|t| site(&t.url) == h).map(|t| t.id).collect();
    for t in tabs {
        renew_view(b, t);
    }
    let name = IDENTITIES.iter().find(|x| x.1 == id).map(|x| x.0).unwrap_or("");
    flash_status(b, &format!("{h} now sees this browser as {}", if id.is_none() { "set in Settings" } else { name }));
}
