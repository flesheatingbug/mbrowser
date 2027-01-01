//! The page's right-click menu: WebKit's own items, with "new window" ones turned into tabs, plus what the
//! Electron build has (plain-text addresses, search / translate the selection, speed dial, bookmark, view source,
//! "Identify this page as"). The text under the pointer comes from login.js's `contextmenu` listener, which the
//! web process sends just before it asks for the menu.

use super::*;
use webkit6::{ContextMenu, ContextMenuAction, ContextMenuItem, HitTestResult};

thread_local! {
    /// (when, selection, word under the pointer)
    static CTX: RefCell<(u64, String, String)> = RefCell::new((0, String::new(), String::new()));
    static IDS: RefCell<Option<Map<String, Value>>> = const { RefCell::new(None) };
    static DEFAULT_UA: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// From the page script: what is selected and the word under the pointer.
pub fn note(text: &str) {
    let Ok(m) = serde_json::from_str::<Value>(text) else { return };
    CTX.with(|c| *c.borrow_mut() = (now_ms(), m["sel"].as_str().unwrap_or("").to_string(), m["word"].as_str().unwrap_or("").to_string()));
}

/// "https://x.y/z", "www.x.y" or a bare domain with a common ending, as a full address; None when the text is not one.
pub fn as_web_address(t: &str) -> Option<String> {
    let t = t.trim().trim_start_matches(['(', '[', '{', '"', '\'', '<']).trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '"', '\'', '>']);
    if t.is_empty() || t.len() > 2000 || t.contains(char::is_whitespace) {
        return None;
    }
    let lower = t.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        let host = host_of(t);
        return (host.contains('.') || host.starts_with("localhost")).then(|| t.to_string());
    }
    if t.contains('@') {
        return None;
    }
    let host = t.split(['/', '?', '#']).next().unwrap_or("");
    let host_l = host.split(':').next().unwrap_or("").to_lowercase();
    let parts: Vec<&str> = host_l.split('.').collect();
    let label_ok = |p: &&str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if parts.len() < 2 || !parts.iter().all(label_ok) {
        return None;
    }
    const TLDS: &[&str] = &[
        "com", "net", "org", "io", "de", "uk", "ie", "eu", "info", "co", "app", "dev", "me", "tv", "us", "ca", "fr", "nl", "es", "it", "ch", "at", "be", "se",
        "no", "dk", "fi", "pl", "ru", "jp", "cn", "in", "au", "nz", "br", "xyz", "online", "site", "tech", "ovh", "gg", "ai", "cloud", "shop", "store", "blog",
        "news", "wiki", "gov", "edu",
    ];
    let tld = parts.last().unwrap();
    let www = parts[0] == "www" && parts.len() >= 3 && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic());
    (www || TLDS.contains(tld)).then(|| format!("https://{t}"))
}

fn short(t: &str, n: usize) -> String {
    let t = t.trim();
    if t.chars().count() > n {
        format!("{}…", t.chars().take(n).collect::<String>())
    } else {
        t.to_string()
    }
}

/// WebKit finds an item's action by its name, so every action needs its own.
fn act(f: impl Fn() + 'static) -> gio::SimpleAction {
    thread_local!(static N: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
    let n = N.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let a = gio::SimpleAction::new(&format!("mb{n}"), None);
    a.connect_activate(move |_, _| f());
    a
}

fn mi(label: &str, f: impl Fn() + 'static) -> ContextMenuItem {
    ContextMenuItem::from_gaction(&act(f), label, None)
}

fn open(b: &B, tab: u32, url: &str, background: bool, private: Option<bool>) {
    let (p, win) = {
        let br = b.borrow();
        (br.tabs.iter().find(|t| t.id == tab).is_some_and(|t| t.private), tab_win(&br, tab))
    };
    let private = private.unwrap_or(p);
    let url = url.to_string();
    let b = b.clone();
    glib::idle_add_local_once(move || {
        open_tab(&b, NewTab { url: Some(&url), private, background, win: if private && !p { None } else { win }, opener: Some(tab), ..Default::default() });
    });
}

fn copy_text(t: &str) {
    if let Some(d) = gdk::Display::default() {
        d.clipboard().set_text(t);
    }
}

pub fn attach(b: &B, view: &WebView, id: u32) {
    let b = b.clone();
    view.connect_context_menu(move |v, menu, hit| {
        build(&b, id, v, menu, hit);
        false
    });
}

fn build(b: &B, tab: u32, v: &WebView, menu: &ContextMenu, hit: &HitTestResult) {
    let url = v.uri().map(|s| s.to_string()).unwrap_or_default();
    let (when, sel, word) = CTX.with(|c| c.borrow().clone());
    let fresh = now_ms().saturating_sub(when) < 2000;
    let (sel, word) = if fresh { (sel, word) } else { (String::new(), String::new()) };
    let link = hit.link_uri().map(|s| s.to_string()).filter(|s| !s.is_empty());
    let image = hit.image_uri().map(|s| s.to_string()).filter(|s| !s.is_empty());
    let media = hit.media_uri().map(|s| s.to_string()).filter(|s| !s.is_empty());
    let editable = hit.context_is_editable();
    let mut out: Vec<ContextMenuItem> = vec![];
    let sep = |out: &mut Vec<ContextMenuItem>| {
        if out.last().is_some_and(|i| !i.is_separator()) {
            out.push(ContextMenuItem::new_separator());
        }
    };

    // a web address written as plain text (selected, or the word under the pointer)
    let plain = if link.is_none() && !editable {
        if !sel.is_empty() { as_web_address(&sel) } else { as_web_address(&word) }
    } else {
        None
    };
    if let Some(p) = plain.clone() {
        let shown = short(p.trim_start_matches("https://").trim_start_matches("http://"), 40);
        let (b1, p1, v1) = (b.clone(), p.clone(), v.clone());
        let _ = b1;
        out.push(mi(&format!("Go to {shown}"), move || v1.load_uri(&p1)));
        let (b1, p1) = (b.clone(), p.clone());
        out.push(mi("Open in New Tab", move || open(&b1, tab, &p1, false, None)));
        let (b1, p1) = (b.clone(), p.clone());
        out.push(mi("Open in New Background Tab", move || open(&b1, tab, &p1, true, None)));
        let (b1, p1) = (b.clone(), p.clone());
        out.push(mi("Open in New Private Tab", move || open(&b1, tab, &p1, false, Some(true))));
        let p1 = p.clone();
        out.push(mi("Copy Address", move || copy_text(&p1)));
        sep(&mut out);
    }

    let had_image_group = image.is_some();
    let mut inspect = None;
    for it in menu.items() {
        match it.stock_action() {
            ContextMenuAction::OpenLinkInNewWindow => {
                if let Some(l) = link.clone() {
                    let (b1, l1) = (b.clone(), l.clone());
                    out.push(mi("Open Link in New Tab", move || open(&b1, tab, &l1, true, None)));
                    let (b1, l1) = (b.clone(), l.clone());
                    out.push(mi("Open Link in New Foreground Tab", move || open(&b1, tab, &l1, false, None)));
                    let (b1, l1) = (b.clone(), l);
                    out.push(mi("Open Link in New Private Tab", move || open(&b1, tab, &l1, false, Some(true))));
                }
            }
            ContextMenuAction::CopyLinkToClipboard => {
                out.push(it);
                if let Some(l) = link.clone().filter(|l| is_web(l)) {
                    let title = hit.link_label().or(hit.link_title()).map(|s| s.to_string()).unwrap_or_default();
                    let b1 = b.clone();
                    out.push(mi("Add Link to Speed Dial", move || {
                        let ok = data::add_speed_dial(&b1, &l, &title);
                        toast(&b1, if ok { "Added to Speed Dial ✓" } else { "Already in Speed Dial" });
                    }));
                }
            }
            ContextMenuAction::OpenImageInNewWindow => {
                if let Some(i) = image.clone() {
                    let (b1, i1) = (b.clone(), i.clone());
                    out.push(mi("Open Image in New Tab", move || open(&b1, tab, &i1, false, None)));
                    let (b1, i1) = (b.clone(), i);
                    out.push(mi("Open Image in New Background Tab", move || open(&b1, tab, &i1, true, None)));
                }
            }
            ContextMenuAction::DownloadImageToDisk => out.push(ContextMenuItem::from_stock_action_with_label(ContextMenuAction::DownloadImageToDisk, "Save Image")),
            ContextMenuAction::OpenVideoInNewWindow | ContextMenuAction::OpenAudioInNewWindow => {
                if let Some(m) = media.clone() {
                    let kind = if it.stock_action() == ContextMenuAction::OpenVideoInNewWindow { "Video" } else { "Audio" };
                    let (b1, m1) = (b.clone(), m.clone());
                    out.push(mi(&format!("Open {kind} in New Tab"), move || open(&b1, tab, &m1, false, None)));
                    let (b1, m1) = (b.clone(), m);
                    out.push(mi(&format!("Open {kind} in New Background Tab"), move || open(&b1, tab, &m1, true, None)));
                }
            }
            ContextMenuAction::OpenFrameInNewWindow => {}
            ContextMenuAction::InspectElement => inspect = Some(it),
            ContextMenuAction::Copy if !editable && !sel.is_empty() => {
                out.push(it);
                let t = sel.clone();
                let (b1, t1) = (b.clone(), t.clone());
                out.push(mi(&format!("Search for “{}”", short(&t, 30)), move || {
                    let st = b1.borrow().settings.clone();
                    let u = search_url(&engine(&st, None), &t1);
                    open(&b1, tab, &u, false, None);
                }));
                let b1 = b.clone();
                out.push(mi(&format!("Translate “{}”", short(&t, 30)), move || {
                    let u = format!("https://translate.google.com/?sl=auto&tl={}&text={}&op=translate", lang(), pct(&t));
                    open(&b1, tab, &u, false, None);
                }));
            }
            _ => {
                if it.is_separator() {
                    sep(&mut out);
                } else {
                    out.push(it);
                }
            }
        }
    }
    if had_image_group {
        if let Some(i) = image.filter(|i| is_web(i)) {
            sep(&mut out);
            let b1 = b.clone();
            out.push(mi("Search for Image", move || open(&b1, tab, &format!("https://lens.google.com/uploadbyurl?url={}", pct(&i)), false, None)));
        }
    }

    // the page itself
    if is_web(&url) && !editable && link.is_none() && media.is_none() {
        sep(&mut out);
        let b1 = b.clone();
        out.push(mi("Bookmark This Page…", move || open_bookmark_popup(&b1)));
        let (b1, u1, v1) = (b.clone(), url.clone(), v.clone());
        out.push(mi("Add Page to Speed Dial", move || {
            let title = v1.title().map(|s| s.to_string()).unwrap_or_default();
            let ok = data::add_speed_dial(&b1, &u1, &title);
            toast(&b1, if ok { "Added to Speed Dial ✓" } else { "Already in Speed Dial" });
        }));
        let b1 = b.clone();
        out.push(mi("Translate Page", move || crate::translate::toggle(&b1)));
        // reader view is always offered on web pages, not only where the page looks like an article
        let reader_on = b.borrow().tabs.iter().find(|t| t.id == tab).is_some_and(|t| t.reader_on);
        let (b1, id1) = (b.clone(), tab);
        out.push(mi(if reader_on { "Exit Reader View" } else { "Reader View" }, move || crate::extra::toggle_reader_id(&b1, id1)));
        // (WebKit does not run actions inside its submenus, so the choices open as our own small menu)
        let at = b.borrow().x.last_ptr.map(|p| (p.1, p.2));
        let (b1, v1) = (b.clone(), v.clone());
        out.push(mi("Identify This Page As…", move || {
            let (b2, v2) = (b1.clone(), v1.clone());
            glib::idle_add_local_once(move || identity_menu_at(&b2, &v2, at));
        }));
        let b1 = b.clone();
        out.push(mi("View Page Source", move || view_source(&b1)));
    }
    if let Some(i) = inspect {
        sep(&mut out);
        out.push(i);
    }
    while out.last().is_some_and(|i| i.is_separator()) {
        out.pop();
    }
    menu.remove_all();
    for it in out {
        menu.append(&it);
    }
}

fn lang() -> String {
    let l = std::env::var("LANG").unwrap_or_default();
    let l: String = l.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    if l.len() == 2 { l.to_lowercase() } else { "en".into() }
}

// ---------------------------------------------------------------- "Identify this page as"

const IDENTITIES: &[(&str, Option<&str>)] = &[("Browser setting (default)", None), ("Chrome", Some("chrome")), ("Firefox", Some("firefox")), ("Safari", Some("safari"))];

fn ua_of(id: &str) -> &'static str {
    match id {
        "firefox" => crate::mitm::FIREFOX_UA,
        "safari" => "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15",
        _ => "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36",
    }
}

fn ids(b: &B) -> Map<String, Value> {
    IDS.with(|m| {
        m.borrow_mut()
            .get_or_insert_with(|| read_json(&b.borrow().data.join("site-identity.json")).and_then(|v| v.as_object().cloned()).unwrap_or_default())
            .clone()
    })
}

fn site(url: &str) -> String {
    host_of(url).split(':').next().unwrap_or("").to_lowercase()
}

/// The identity remembered for this page's site (site-identity.json, this computer only).
pub fn identity_for(b: &B, url: &str) -> Option<String> {
    let h = site(url);
    if h.is_empty() {
        return None;
    }
    ids(b).get(&h).and_then(|v| v.as_str()).map(String::from)
}

/// Settings > General > Identify as (`general.browserId`) for a page without its own choice. WebKit's own name
/// gets refused by some sites (neowin's forum answered every post with 403; Firefox worked), and a Chrome name on
/// WebKit is caught by Cloudflare's checks, so Automatic means Firefox here; "none" keeps WebKit's own.
pub fn mode_identity(b: &B, _url: &str) -> Option<String> {
    let mode = s_str(&b.borrow().settings, "general.browserId");
    match mode.as_str() {
        "none" => None,
        "chrome" | "safari" | "firefox" => Some(mode),
        _ => Some("firefox".into()),
    }
}

/// A new view starts with the identity of Settings, so most pages never need the reload in `apply`.
pub fn set_default(b: &B, v: &WebView) {
    let Some(s) = WebViewExt::settings(v) else { return };
    let now = s.user_agent().map(|x| x.to_string()).unwrap_or_default();
    DEFAULT_UA.with(|d| {
        if d.borrow().is_none() {
            *d.borrow_mut() = Some(now.clone());
        }
    });
    if let Some(id) = mode_identity(b, "") {
        s.set_user_agent(Some(ua_of(&id)));
    }
}

/// Give the view the identity its page's site wants. True when it changed (the page should load again).
pub fn apply(b: &B, v: &WebView, url: &str) -> bool {
    if !is_web(url) {
        return false;
    }
    let Some(s) = WebViewExt::settings(v) else { return false };
    let now = s.user_agent().map(|x| x.to_string()).unwrap_or_default();
    DEFAULT_UA.with(|d| {
        if d.borrow().is_none() {
            *d.borrow_mut() = Some(now.clone());
        }
    });
    // sites in "Connect like Firefox" must say the Firefox version whose handshake they get
    let forced = crate::mitm::wants(&site(url)).then(|| "firefox".to_string());
    let want = match forced.or_else(|| identity_for(b, url)).or_else(|| mode_identity(b, url)) {
        Some(id) => ua_of(&id).to_string(),
        None => DEFAULT_UA.with(|d| d.borrow().clone().unwrap_or_default()),
    };
    if want.is_empty() || want == now {
        return false;
    }
    s.set_user_agent(Some(&want));
    true
}

pub fn set_identity(b: &B, url: &str, id: Option<&str>) {
    let h = site(url);
    if h.is_empty() {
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
    write_json(&b.borrow().data.join("site-identity.json"), &Value::Object(m.clone()));
    IDS.with(|x| *x.borrow_mut() = Some(m));
    let views: Vec<(WebView, String)> = b.borrow().tabs.iter().filter(|t| site(&t.url) == h).map(|t| (t.view.clone(), t.url.clone())).collect();
    for (v, u) in views {
        apply(b, &v, &u);
        v.reload_bypass_cache();
    }
    let name = IDENTITIES.iter().find(|x| x.1 == id).map(|x| x.0).unwrap_or("");
    toast(b, &format!("{h} now sees this browser as {}", if id.is_none() { "set in Settings".to_string() } else { name.to_string() }));
}

fn identity_menu_at(b: &B, v: &WebView, at: Option<(f64, f64)>) {
    let ui = {
        let br = b.borrow();
        br.tabs.iter().find(|t| &t.view == v).and_then(|t| win_ui(&br, t.win))
    };
    let Some(ui) = ui else { return };
    let p = at.and_then(|(x, y)| ui.win.compute_point(&ui.over, &gtk::graphene::Point::new(x as f32, y as f32)));
    show_identity_menu(b, ui.over.upcast_ref(), p.map(|p| (p.x() as f64, p.y() as f64)));
}

/// The main menu's "Identify this page as…": the same choices as a small menu.
pub fn identity_menu(b: &B, parent: &gtk::Widget) {
    show_identity_menu(b, parent, None);
}

fn show_identity_menu(b: &B, parent: &gtk::Widget, at: Option<(f64, f64)>) {
    let Some(url) = active_view(b).and_then(|v| v.uri()).map(|s| s.to_string()) else { return };
    if !is_web(&url) {
        toast(b, "Open a web page first.");
        return;
    }
    let cur = identity_for(b, &url);
    let mut items = vec![];
    for (label, id) in IDENTITIES {
        let mark = if cur.as_deref() == *id { "✓  " } else { "     " };
        let (b1, u1, id1) = (b.clone(), url.clone(), id.map(String::from));
        items.push(item(&format!("{mark}{label}"), move || set_identity(&b1, &u1, id1.as_deref())));
    }
    popup_menu(parent, at, items);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses() {
        assert_eq!(as_web_address("example.com/x").as_deref(), Some("https://example.com/x"));
        assert_eq!(as_web_address("(www.foo.ie).").as_deref(), Some("https://www.foo.ie"));
        assert_eq!(as_web_address("https://a.b/c").as_deref(), Some("https://a.b/c"));
        assert_eq!(as_web_address("hello"), None);
        assert_eq!(as_web_address("me@x.com"), None);
        assert_eq!(as_web_address("file.txt"), None);
    }
}
