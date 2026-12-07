//! Reader view, tab stacks and names, the content blocker, profiles and a few small pages' needs.

use super::*;

pub fn base_dir() -> PathBuf {
    crate::config_base().join("mbrowser-rs")
}

pub fn profile_id() -> String {
    std::env::args().find_map(|a| a.strip_prefix("--profile=").map(|s| s.to_string())).unwrap_or_else(|| "default".into())
}

// ---------------------------------------------------------------- reader view

fn run_reader(b: &B, id: u32, call: &str, channel: &str) {
    let (view, root) = {
        let br = b.borrow();
        (br.tabs.iter().find(|t| t.id == id).map(|t| t.view.clone()), br.root.clone())
    };
    let Some(view) = view else { return };
    let Ok(js) = std::fs::read_to_string(root.join("assets/reader.js")) else { return };
    let script = format!(
        "{js};Promise.resolve(window.__mbReader.{call}()).then(function(r){{window.ipc.postMessage(JSON.stringify({{k:'s',ch:'{channel}',a:[r],src:'tab:{id}'}}))}}).catch(function(){{}});"
    );
    view.run_js(&script);
}

/// After a page has loaded: is it an article? (drives the address-bar button)
pub fn detect_reader(b: &B, id: u32) {
    let b = b.clone();
    glib::timeout_add_local_once(Duration::from_millis(700), move || {
        let ok = b.borrow().tabs.iter().find(|t| t.id == id).map_or(false, |t| is_web(&t.url) && !t.reader_on);
        if ok {
            run_reader(&b, id, "check", "reader:found");
        }
    });
}

pub fn toggle_reader(b: &B) {
    let id = b.borrow().active;
    run_reader(b, id, "toggle", "reader:toggled");
}

// ---------------------------------------------------------------- stacks

fn prune_stacks(br: &mut Br) {
    let mut count: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for t in &br.tabs {
        if let Some(g) = &t.group {
            *count.entry(g.clone()).or_insert(0) += 1;
        }
    }
    for t in br.tabs.iter_mut() {
        if t.group.as_ref().map_or(false, |g| count.get(g).copied().unwrap_or(0) < 2) {
            t.group = None;
        }
    }
}

pub fn stack_tabs(b: &B, drag: u32, target: u32) {
    {
        let mut br = b.borrow_mut();
        if drag == target {
            return;
        }
        let (Some(a), Some(t)) = (br.tabs.iter().find(|t| t.id == drag), br.tabs.iter().find(|t| t.id == target)) else { return };
        if a.pinned || t.pinned {
            return;
        }
        let gid = t.group.clone().unwrap_or_else(|| format!("s{}_{}", drag, now_ms()));
        for x in br.tabs.iter_mut().filter(|x| x.id == drag || x.id == target) {
            x.group = Some(gid.clone());
        }
        // the dropped tab sits right after the last tab of the stack
        if let Some(pos) = br.tabs.iter().position(|x| x.id == drag) {
            let t = br.tabs.remove(pos);
            let last = br.tabs.iter().rposition(|x| x.group.as_deref() == Some(&gid)).map(|i| i + 1).unwrap_or(br.tabs.len());
            br.tabs.insert(last, t);
        }
        prune_stacks(&mut br);
    }
    push(b);
    schedule_save(b);
}

pub fn unstack(b: &B, id: u32, whole: bool) {
    {
        let mut br = b.borrow_mut();
        let Some(g) = br.tabs.iter().find(|t| t.id == id).and_then(|t| t.group.clone()) else { return };
        for x in br.tabs.iter_mut().filter(|x| x.group.as_deref() == Some(&g) && (whole || x.id == id)) {
            x.group = None;
        }
        prune_stacks(&mut br);
    }
    push(b);
    schedule_save(b);
}

// ---------------------------------------------------------------- content blocker

const BUILTIN: &str = "doubleclick.net googlesyndication.com googleadservices.com google-analytics.com googletagmanager.com googletagservices.com adservice.google.com adnxs.com adsrvr.org advertising.com amazon-adsystem.com criteo.com criteo.net taboola.com outbrain.com scorecardresearch.com quantserve.com moatads.com rubiconproject.com pubmatic.com openx.net casalemedia.com smartadserver.com 2mdn.net serving-sys.com adform.net bidswitch.net sharethrough.com teads.tv zedo.com yieldmo.com facebook.net hotjar.com mixpanel.com segment.io fullstory.com crazyegg.com mouseflow.com demdex.net omtrdc.net everesttech.net bluekai.com krxd.net exelator.com rlcdn.com ads-twitter.com ads.linkedin.com snap.licdn.com analytics.tiktok.com amplitude.com parsely.com chartbeat.net mc.yandex.ru adsymptotic.com media.net adition.com revcontent.com mgid.com zemanta.com 33across.com lijit.com sovrn.com indexww.com";

fn hosts_list(custom: &str) -> Vec<String> {
    let mut hosts: Vec<String> = BUILTIN.split_whitespace().map(|s| s.to_string()).collect();
    for line in custom.lines() {
        let l = line.trim().trim_start_matches("||").trim_end_matches('^').to_lowercase();
        if !l.is_empty() && !l.starts_with('#') && !l.starts_with('!') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
            hosts.push(l);
        }
    }
    hosts
}

/// Third-party tracker hosts are blocked by a script that runs before the page (in every frame): it refuses
/// fetch, XHR, beacons and script/img/iframe sources that point at a listed host.
/// Sites the blocker leaves alone: web mail and sign-in pages that break when their own ad or telemetry calls fail
/// (Outlook / Hotmail), plus the user's own "allow" list (privacy.allowSites, the shield button).
const ALLOW_BUILTIN: &[&str] = &["outlook.live.com", "outlook.office.com", "outlook.office365.com", "outlook.cloud.microsoft", "login.live.com", "login.microsoftonline.com", "account.live.com", "account.microsoft.com"];

fn blocker_script(hosts: &[String], allow: &[String]) -> String {
    format!(
        "(function(){{var A={},hn=location.hostname.replace(/^www\\./,'');for(var j=0;j<A.length;j++){{if(hn===A[j]||hn.endsWith('.'+A[j]))return}}var H={};function bad(u){{try{{var x=new URL(u,location.href);if(x.hostname===location.hostname)return false;var h=x.hostname;for(var i=0;i<H.length;i++){{if(h===H[i]||h.endsWith('.'+H[i]))return true}}}}catch(e){{}}return false}}\
var f=window.fetch;if(f)window.fetch=function(a){{var u=a&&a.url||a;if(bad(String(u)))return Promise.reject(new TypeError('blocked'));return f.apply(this,arguments)}};\
var o=XMLHttpRequest.prototype.open;XMLHttpRequest.prototype.open=function(m,u){{if(bad(String(u)))u='about:blank';return o.apply(this,arguments)}};\
if(navigator.sendBeacon){{var sb=navigator.sendBeacon.bind(navigator);navigator.sendBeacon=function(u,d){{return bad(String(u))?false:sb(u,d)}}}}\
var sa=Element.prototype.setAttribute;Element.prototype.setAttribute=function(n,v){{if((n==='src'||n==='href')&&/^(SCRIPT|IMG|IFRAME|LINK)$/.test(this.tagName)&&bad(String(v)))return;return sa.apply(this,arguments)}};\
['src'].forEach(function(p){{[HTMLScriptElement,HTMLImageElement,HTMLIFrameElement].forEach(function(C){{var d=Object.getOwnPropertyDescriptor(C.prototype,p);if(d&&d.set)Object.defineProperty(C.prototype,p,{{get:d.get,set:function(v){{if(bad(String(v)))return;d.set.call(this,v)}},configurable:true}})}})}});}})();",
        json!(allow),
        json!(hosts)
    )
}

pub fn init_blocker(b: &B) {
    let custom = s_str(&b.borrow().settings, "privacy.customBlocklist");
    let mut allow: Vec<String> = ALLOW_BUILTIN.iter().map(|s| s.to_string()).collect();
    if let Some(a) = b.borrow().settings["privacy"]["allowSites"].as_array() {
        allow.extend(a.iter().filter_map(|x| x.as_str()).map(|x| x.trim_start_matches("www.").to_lowercase()));
    }
    // hosts the user allowed from the site-info list are never blocked
    let never: Vec<String> = b.borrow().settings["privacy"]["allowHosts"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_lowercase())).collect()).unwrap_or_default();
    let hosts: Vec<String> = hosts_list(&custom).into_iter().filter(|h| !never.contains(h)).collect();
    b.borrow_mut().x.filter = Some(blocker_script(&hosts, &allow));
}

fn wanted(br: &Br) -> bool {
    s_bool(&br.settings, "privacy.blockTrackers", true)
}

/// The blocker script for a new tab, when the blocker is on.
pub fn filter_script(b: &B) -> Option<String> {
    let br = b.borrow();
    br.x.filter.clone().filter(|_| wanted(&br))
}

/// A view keeps the scripts it was made with, so the active tab gets a new view with the current
/// blocker (its back/forward list starts again).
pub fn reload_with_blocker(b: &B) {
    let id = b.borrow().active;
    crate::renew_view(b, id);
}

/// The name a site is allowed under: its host without www.
pub fn site_key(url: &str) -> String {
    if !is_web(url) {
        return String::new();
    }
    host_of(url).split(':').next().unwrap_or("").trim_start_matches("www.").to_lowercase()
}

pub fn site_allowed(settings: &Value, site: &str) -> bool {
    settings["privacy"]["allowSites"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str().map(|s| s.trim_start_matches("www.").to_lowercase()) == Some(site.to_string())))
}

/// The shield button: blocker off / on for this site (as Electron), then reload. With the blocker off everywhere it turns it on.
pub fn toggle_site_blocking(b: &B) {
    let on = s_bool(&b.borrow().settings, "privacy.blockTrackers", true);
    let url = b.borrow().tabs.iter().find(|t| t.id == b.borrow().active).map(|t| t.url.clone()).unwrap_or_default();
    let site = site_key(&url);
    if !on {
        data::apply_setting(b, "privacy.blockTrackers", json!(true));
    } else if !site.is_empty() {
        let mut list: Vec<Value> = b.borrow().settings["privacy"]["allowSites"].as_array().cloned().unwrap_or_default();
        let before = list.len();
        list.retain(|x| x.as_str().map(|s| s.trim_start_matches("www.").to_lowercase()) != Some(site.clone()));
        if list.len() == before {
            list.push(json!(site));
        }
        data::apply_setting(b, "privacy.allowSites", Value::Array(list));
    } else {
        return;
    }
    reload_with_blocker(b);
}

pub fn settings_changed(b: &B, path: &str) {
    if path == "general.homeNetwork" || path == "general" {
        crate::homenet::apply(b, false);
    }
    if path.starts_with("privacy.customBlocklist") || path.starts_with("privacy.allowSites") || path.starts_with("privacy.allowHosts") || path == "privacy" {
        init_blocker(b);
    }
}

// ---------------------------------------------------------------- profiles

fn profiles_file() -> PathBuf {
    base_dir().join("profiles.json")
}

pub fn load_profiles() -> Value {
    let mut v = read_json(&profiles_file()).filter(|v| v.is_object()).unwrap_or(json!({}));
    // drop entries that are not profiles (no id)
    if let Some(a) = v["profiles"].as_array_mut() {
        a.retain(|p| p["id"].as_str().is_some_and(|s| !s.is_empty()));
    }
    if !v["profiles"].is_array() || v["profiles"].as_array().map_or(true, |a| a.is_empty()) {
        v["profiles"] = json!([{"id": "default", "name": "Default", "color": "#5b8cff", "avatar": ""}]);
    }
    v
}

pub fn save_profiles(v: &Value) {
    let _ = std::fs::create_dir_all(base_dir());
    // holds the password hashes, so only this user may read it
    crate::homenet::write_private(&profiles_file(), &serde_json::to_string_pretty(v).unwrap_or_default());
}

pub fn profile_info(id: &str) -> Value {
    let v = load_profiles();
    v["profiles"].as_array().and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(id)).cloned()).unwrap_or(json!({"id": id, "name": "Default", "color": "#5b8cff"}))
}

pub fn profile_dir(id: &str) -> PathBuf {
    if id == "default" { base_dir() } else { base_dir().join("profiles").join(id) }
}

/// Start another copy of the browser. From an AppImage this must be the AppImage file itself: the
/// binary inside it lives in a mount that disappears when this copy quits.
pub fn spawn_self(args: &[String], unlocked: Option<&str>) {
    let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok().map(crate::strip_verbatim));
    let Some(exe) = exe else { return };
    // starting this same profile again (restart): the new copy must not hand over to this one
    if args.iter().any(|a| *a == format!("--profile={}", profile_id())) {
        crate::release_instance();
    }
    let mut c = std::process::Command::new(exe);
    c.args(args);
    if let Some(id) = unlocked {
        c.env("MB_UNLOCKED", id);
    }
    let _ = c.spawn();
}

const RESET_FILES: &[&str] = &[
    "bookmarks.json", "bookmark-folders.json", "history.json", "history-bin.json", "history-del.json", "notes.json", "settings.json",
    "vault.json", "session.json", "closed.json", "syncstate.json", "vault-remember.key.plain", "vault-device.key.plain", "dialicons",
    "zoom.json", "site-identity.json", "lock.json", "tablist.json", "web",
];

pub fn profiles_invoke(b: &B, ch: &str, a: &[Value]) -> Option<Value> {
    let cur = profile_id();
    let mut v = load_profiles();
    Some(match ch {
        "profiles:list" => {
            let list: Vec<Value> = v["profiles"].as_array().map(|a| a.iter().map(lock::public).collect()).unwrap_or_default();
            json!({"profiles": list, "current": cur, "askAtStart": v["askAtStart"].as_bool().unwrap_or(false)})
        }
        "profiles:create" => {
            let o = a.get(0).cloned().unwrap_or(json!({}));
            let name = o["name"].as_str().unwrap_or("").trim().to_string();
            if name.is_empty() {
                return Some(json!({"error": "Enter a profile name."}));
            }
            let slug: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().trim_matches('-').chars().take(16).collect();
            let id = format!("{}-{:x}", if slug.is_empty() { "p".to_string() } else { slug }, now_ms() % 0xfffff);
            const COLORS: [&str; 8] = ["#5b8cff", "#2ec4b6", "#f4a261", "#e76f51", "#c77dff", "#ef476f", "#8ac926", "#ffd166"];
            let n = v["profiles"].as_array().map_or(0, |a| a.len());
            let color = o["color"].as_str().filter(|c| c.len() == 7 && c.starts_with('#')).unwrap_or(COLORS[n % COLORS.len()]);
            if v["profiles"].as_array().is_some_and(|a| a.iter().any(|p| p["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&name)))) {
                return Some(json!({"error": "A profile with that name already exists."}));
            }
            let mut p = json!({"id": id, "name": name, "color": color, "avatar": o["avatar"].as_str().unwrap_or("")});
            if let Some(pw) = o["password"].as_str().filter(|s| !s.is_empty()) {
                p["pw"] = lock::make_pw(pw);
            }
            if let Some(arr) = v["profiles"].as_array_mut() {
                arr.push(p);
            }
            save_profiles(&v);
            json!({"ok": true, "id": id})
        }
        "profiles:update" => {
            let id = arg_str(a, 0);
            let o = a.get(1).cloned().unwrap_or(json!({}));
            let mut found = false;
            if let Some(arr) = v["profiles"].as_array_mut() {
                for p in arr.iter_mut().filter(|p| p["id"].as_str() == Some(&id)) {
                    found = true;
                    for k in ["name", "color", "avatar"] {
                        if let Some(x) = o.get(k) {
                            if k == "name" && x.as_str().map_or(true, |s| s.trim().is_empty()) {
                                continue;
                            }
                            p[k] = x.clone();
                        }
                    }
                }
            }
            if !found {
                return Some(json!({"error": "No such profile."}));
            }
            save_profiles(&v);
            push(b);
            json!({"ok": true})
        }
        "profiles:remove" => {
            let id = arg_str(a, 0);
            if id == cur {
                return Some(json!({"error": "Open another profile first; this one is in use."}));
            }
            if id == "default" {
                return Some(json!({"error": "The default profile cannot be removed."}));
            }
            let Some(p) = v["profiles"].as_array().and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(&id)).cloned()) else {
                return Some(json!({"error": "Unknown profile."}));
            };
            if p["pw"].is_object() && !lock::check(&p["pw"], &arg_str(a, 1)) {
                std::thread::sleep(Duration::from_millis(400));
                return Some(json!({"error": "The password is wrong."}));
            }
            for k in ["default", "lastProfile"] {
                if v[k].as_str() == Some(id.as_str()) {
                    if let Some(o) = v.as_object_mut() { o.remove(k); }
                }
            }
            if let Some(arr) = v["profiles"].as_array_mut() {
                arr.retain(|p| p["id"].as_str() != Some(&id));
            }
            save_profiles(&v);
            let _ = std::fs::remove_dir_all(profile_dir(&id));
            json!({"ok": true})
        }
        "profiles:open" => {
            let id = arg_str(a, 0);
            if !v["profiles"].as_array().is_some_and(|a| a.iter().any(|p| p["id"].as_str() == Some(&id))) {
                return Some(json!(false));
            }
            spawn_self(&[format!("--profile={id}")], None);
            json!(true)
        }
        "profiles:addWindow" => {
            new_tab(b, Some("my://addprofile"), false, false);
            json!(true)
        }
        "profiles:askAtStart" => {
            v["askAtStart"] = json!(a.get(0).and_then(|x| x.as_bool()).unwrap_or(false));
            save_profiles(&v);
            json!(true)
        }
        "profiles:setDefault" => {
            v["default"] = json!(arg_str(a, 0));
            save_profiles(&v);
            json!(true)
        }
        "profiles:setOpenLast" => {
            v["openLast"] = json!(a.get(0).and_then(|x| x.as_bool()).unwrap_or(false));
            save_profiles(&v);
            json!({"ok": true})
        }
        "profiles:getPrefs" => json!({"defaultProfile": v["default"].as_str().unwrap_or("default"), "openLastProfile": v["openLast"].as_bool().unwrap_or(false), "lastProfile": cur, "current": cur}),
        "profiles:setPassword" => {
            let (id, new_pw, old_pw) = (arg_str(a, 0), arg_str(a, 1), arg_str(a, 2));
            let Some(p) = v["profiles"].as_array_mut().and_then(|a| a.iter_mut().find(|p| p["id"].as_str() == Some(&id))) else {
                return Some(json!({"error": "Unknown profile."}));
            };
            if p["pw"].is_object() && !lock::check(&p["pw"], &old_pw) {
                std::thread::sleep(Duration::from_millis(400));
                return Some(json!({"error": "The current password is wrong."}));
            }
            if new_pw.is_empty() {
                if let Some(o) = p.as_object_mut() { o.remove("pw"); }
            } else {
                p["pw"] = lock::make_pw(&new_pw);
            }
            save_profiles(&v);
            json!({"ok": true})
        }
        "profiles:resetData" => {
            let id = { let s = arg_str(a, 0); if s.is_empty() { cur.clone() } else { s } };
            if !v["profiles"].as_array().is_some_and(|a| a.iter().any(|p| p["id"].as_str() == Some(&id))) && id != "default" {
                return Some(json!({"error": "Unknown profile."}));
            }
            let dir = profile_dir(&id);
            // the data files only (the default profile's folder also holds the other profiles)
            for f in RESET_FILES {
                let p = dir.join(f);
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
            if id == cur {
                // start again from scratch: nothing of this run may be written back
                spawn_self(&[format!("--profile={id}")], Some(&id));
                std::process::exit(0);
            }
            json!({"ok": true})
        }
        _ => return None,
    })
}

// ---------------------------------------------------------------- everything else the pages ask for

pub fn invoke(b: &B, ch: &str, a: &[Value]) -> Option<Value> {
    if ch.starts_with("profiles:") {
        return profiles_invoke(b, ch, a);
    }
    Some(match ch {
        "blocker:status" => json!({"enabled": wanted(&b.borrow()), "ready": b.borrow().x.filter.is_some(), "hosts": BUILTIN.split_whitespace().count(), "lists": [], "updated": 0}),
        "blocker:update" => json!({"ok": true}),
        "cert:allow" => {
            let host = arg_str(a, 0);
            let mut list: Vec<Value> = b.borrow().settings["privacy"]["certExceptions"].as_array().cloned().unwrap_or_default();
            if !host.is_empty() && !list.iter().any(|x| x.as_str() == Some(&host)) {
                list.push(json!(host));
            }
            data::apply_setting(b, "privacy.certExceptions", Value::Array(list));
            json!(true)
        }
        "default:status" => json!({"supported": true, "isDefault": false}),
        "default:set" => {
            #[cfg(not(windows))]
            let _ = std::process::Command::new("xdg-settings").args(["set", "default-web-browser", "mbrowser.desktop"]).spawn();
            #[cfg(windows)]
            let _ = std::process::Command::new("cmd").args(["/c", "start", "ms-settings:defaultapps"]).spawn();
            json!(true)
        }
        "thumb:refresh" => crate::thumbs::refresh(b, a.get(0).and_then(|v| v.as_array()).map(|v| v.as_slice()).unwrap_or(&[])),
        "icon:apply" => {
            // a new window and taskbar icon now; the Start menu shortcut keeps the program's own icon
            let kind = a.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            let (root, ok) = (b.borrow().root.clone(), true);
            let icon = crate::png_icon(&crate::icon_png(&root, &kind));
            let ok = ok && icon.is_some();
            b.borrow().win.set_window_icon(icon);
            json!({"window": ok, "launcher": "none"})
        }
        "folder:pick" => match rfd::FileDialog::new().set_title("Choose a folder").pick_folder() {
            Some(p) => json!({"path": p.to_string_lossy()}),
            None => json!({"canceled": true}),
        },
        "app:relaunch" => {
            spawn_self(&[format!("--profile={}", profile_id())], Some(&profile_id()));
            crate::quit();
            json!(true)
        }
        "app:check-updates" | "app:install-update" | "app:auto-install" => json!({"ok": true}),
        "app:update-info" => json!({"upToDate": true, "build": 0}),
        "lock:info" | "lock:has" => json!({"locked": false, "has": false}),
        "lock:set" | "lock:unlock" => json!({"error": "The lock screen is not part of the Rust build yet."}),
        "cloud:info" => json!({"provider": "", "connected": false, "hasKey": false, "ready": false, "account": "", "backend": "server",
            "gClientId": "", "gClientSecret": "", "msClientId": "", "builtin": {"gdrive": {"id": false, "secret": false}, "onedrive": {"id": false, "secret": false}}}),
        "cloud:backend" | "cloud:connect" | "cloud:passphrase" | "cloud:disconnect" => json!({"error": "Google Drive and OneDrive sync are not part of the Rust build yet. Use your own server."}),
        "homenet:list" => json!({"servers": [], "active": ""}),
        "vault:status" => json!({"exists": false, "unlocked": false, "count": null, "autoLock": 15, "deviceMode": true, "mode": "device", "remember": true, "syncReady": false, "safeStorageAvailable": false}),
        "vault:setup" | "vault:unlock" | "vault:save" | "vault:join" | "vault:setMode" => json!({"error": "The password vault is not part of the Rust build yet."}),
        "pw:action" => json!(false),
        "import:detect" => json!([]),
        "wizard:status" => Value::Null,
        _ => return None,
    })
}

pub fn send(b: &B, ch: &str, a: &[Value], src: &str) -> bool {
    match ch {
        "tab:rename" => {
            if let Some(id) = a.get(0).and_then(|v| v.as_u64()) {
                let n: String = arg_str(a, 1).trim().chars().take(80).collect();
                with_tab(b, id as u32, |t| t.custom = if n.is_empty() { None } else { Some(n) });
                push(b);
                schedule_save(b);
            }
        }
        "tab:stack" => {
            if let (Some(x), Some(y)) = (a.get(0).and_then(|v| v.as_u64()), a.get(1).and_then(|v| v.as_u64())) {
                stack_tabs(b, x as u32, y as u32);
            }
        }
        "reader:toggle" => toggle_reader(b),
        "reader:found" => {
            if let Some(id) = src.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok()) {
                let ok = a.get(0).and_then(|v| v.as_bool()).unwrap_or(false);
                with_tab(b, id, |t| t.readable = ok);
                push(b);
            }
        }
        "reader:toggled" => {
            if let Some(id) = src.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok()) {
                let r = arg_str(a, 0);
                with_tab(b, id, |t| t.reader_on = r == "on");
                push(b);
            }
        }
        "translate:page" => {
            let u = b.borrow().tabs.iter().find(|t| t.id == b.borrow().active).map(|t| t.url.clone()).unwrap_or_default();
            if is_web(&u) {
                if let Some(v) = active_view(b) {
                    v.load_uri(&format!("https://translate.google.com/translate?sl=auto&tl=en&u={}", pct(&u)));
                }
            }
        }
        _ => return false,
    }
    true
}
