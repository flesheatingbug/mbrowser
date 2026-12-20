//! mbrowser on the system web engine: WebView2 (Microsoft Edge) on Windows, WebKitGTK on Linux (for testing).
//!
//! The browser's own interface is Electron's: ui.html (tab strip, toolbar, status bar), overlay.html (menus,
//! suggestions, find) and every my:// page run unchanged. They talk to the program through `window.api` /
//! `window.browser`; a small shim turns those calls into messages to Rust (`window.ipc.postMessage`) and Rust
//! answers them with `window.__res` / `window.__emit`. Each tab is its own web view inside the one window.
//!
//! my:// pages are served by a custom protocol. WebView2 only has those as `http://mbrowser.<host>/`, so the
//! engine sees `mbrowser://` (Linux) or `http://mbrowser.` (Windows) URLs; `to_engine` / `from_engine` convert,
//! and the text of served pages has `my://` rewritten the same way.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod data;
mod idle;
mod addprofile;
mod extra;
mod homenet;
mod lock;
mod more;
mod pw;
mod sync;
mod thumbs;
mod dl;
mod dlown;
mod wins;
mod update;
mod vault;
mod wallpaper;
mod wizard;
mod translate;
mod freeze;
mod defbrowser;

use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Window, WindowBuilder};
use wry::{NewWindowResponse, PageLoadEvent, Rect, RequestAsyncResponder, WebContext, WebViewBuilder};

const TAB_H: f64 = 38.0;
const TOOL_H: f64 = 50.0;
const STATUS_H: f64 = 32.0;
const SCHEME: &str = "mbrowser";

// ---------------------------------------------------------------- timers (the same calls the GTK ports use)

pub mod glib {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    pub enum ControlFlow {
        Continue,
        Break,
    }

    enum Job {
        Once(Box<dyn FnOnce()>),
        Every(Duration, Box<dyn FnMut() -> ControlFlow>),
    }

    thread_local! {
        static TIMERS: RefCell<Vec<(Instant, Job)>> = const { RefCell::new(Vec::new()) };
    }

    pub fn timeout_add_local_once(d: Duration, f: impl FnOnce() + 'static) {
        TIMERS.with(|t| t.borrow_mut().push((Instant::now() + d, Job::Once(Box::new(f)))));
    }

    pub fn timeout_add_local(d: Duration, f: impl FnMut() -> ControlFlow + 'static) {
        TIMERS.with(|t| t.borrow_mut().push((Instant::now() + d, Job::Every(d, Box::new(f)))));
    }

    pub fn timeout_add_seconds_local(s: u32, f: impl FnMut() -> ControlFlow + 'static) {
        timeout_add_local(Duration::from_secs(s as u64), f)
    }

    /// When the next timer is due.
    pub fn next_due() -> Option<Instant> {
        TIMERS.with(|t| t.borrow().iter().map(|x| x.0).min())
    }

    /// Runs the timers that are due; returns when the next one is.
    pub fn run_due() -> Option<Instant> {
        let now = Instant::now();
        let due: Vec<(Instant, Job)> = TIMERS.with(|t| {
            let mut t = t.borrow_mut();
            let mut due = vec![];
            let mut i = 0;
            while i < t.len() {
                if t[i].0 <= now {
                    due.push(t.remove(i));
                } else {
                    i += 1;
                }
            }
            due
        });
        for (_, job) in due {
            match job {
                Job::Once(f) => f(),
                Job::Every(d, mut f) => {
                    if let ControlFlow::Continue = f() {
                        TIMERS.with(|t| t.borrow_mut().push((Instant::now() + d, Job::Every(d, f))));
                    }
                }
            }
        }
        TIMERS.with(|t| t.borrow().iter().map(|x| x.0).min())
    }
}

thread_local! {
    static QUIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// > 0 while code outside the event handler (a WebView2 callback) works on the browser state
    static NESTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// events that arrived while the state was busy; handled as soon as it is free
    static DEFERRED: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
    static WAKE_POSTED: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    static DEFERRED_LAYOUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn quit() {
    QUIT.with(|q| q.set(true));
}

// ---------------------------------------------------------------- web views

pub type WebView = Rc<wry::WebView>;

pub trait ViewExt {
    fn run_js(&self, js: &str);
    fn load_uri(&self, u: &str);
    fn grab_focus(&self);
}

impl ViewExt for wry::WebView {
    fn run_js(&self, js: &str) {
        let _ = self.evaluate_script(js);
    }
    fn load_uri(&self, u: &str) {
        let _ = self.load_url(&to_engine(u));
    }
    fn grab_focus(&self) {
        let _ = self.focus();
    }
}

fn engine_prefix() -> &'static str {
    if cfg!(windows) {
        "http://mbrowser."
    } else {
        "mbrowser://"
    }
}

/// my://x as the engine loads it
pub fn to_engine(u: &str) -> String {
    match u.strip_prefix("my://") {
        Some(r) => format!("{}{r}", engine_prefix()),
        None => u.to_string(),
    }
}

/// the engine's URL as the rest of the program (and the user) sees it
pub fn from_engine(u: &str) -> String {
    for p in ["mbrowser://", "http://mbrowser.", "https://mbrowser."] {
        if let Some(r) = u.strip_prefix(p) {
            return format!("my://{r}");
        }
    }
    u.to_string()
}

/// every string inside a message from a page, converted back
fn from_engine_deep(v: &mut Value) {
    match v {
        Value::String(s) if s.contains("mbrowser") => *s = from_engine(s),
        Value::Array(a) => a.iter_mut().for_each(from_engine_deep),
        Value::Object(o) => o.values_mut().for_each(from_engine_deep),
        _ => {}
    }
}

// ---------------------------------------------------------------- state

pub struct Tab {
    pub id: u32,
    /// None for a tab restored from the last session that has not been shown yet: its view (and page) is made
    /// when it is first shown (`ensure_view`), so a big session does not load every page at start
    pub view: Option<WebView>,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub pinned: bool,
    pub private: bool,
    pub muted: bool,
    pub hover: String,
    pub custom: Option<String>,
    pub group: Option<String>,
    pub readable: bool,
    pub reader_on: bool,
    pub zoom: f64,
    /// "Identify this page as" the view was made with (None = the engine's own)
    pub ua: Option<String>,
    /// pages this tab has shown (our own record: WebView2 cannot hand its history to another view) and where it is
    pub hist: Vec<String>,
    pub hidx: usize,
    /// history before / after the view's own (a duplicated tab): Back past the view's first page swaps to these
    pub vback: Vec<String>,
    pub vfwd: Vec<String>,
    /// the next finished page replaces the current entry (we went there with location.replace)
    pub vnav: bool,
}

impl Tab {
    fn note_visit(&mut self, u: &str) {
        if u.is_empty() || u == "about:blank" {
            return;
        }
        if std::mem::take(&mut self.vnav) && !self.hist.is_empty() {
            self.hist[self.hidx] = u.to_string();
            return;
        }
        if self.hist.get(self.hidx).is_some_and(|x| x == u) {
            return;
        }
        if self.hidx > 0 && self.hist[self.hidx - 1] == u {
            self.hidx -= 1;
            return;
        }
        if self.hist.get(self.hidx + 1).is_some_and(|x| x == u) {
            self.hidx += 1;
            return;
        }
        if !self.hist.is_empty() {
            self.hist.truncate(self.hidx + 1);
        }
        self.hist.push(u.to_string());
        if self.hist.len() > 60 {
            self.hist.remove(0);
        }
        self.hidx = self.hist.len() - 1;
    }
}

#[derive(Default)]
pub struct Ext {
    folders: Vec<String>,
    notes: Vec<Value>,
    hbin: Vec<Value>,
    defaults: Value,
    b_rev: i64,
    h_rev: i64,
    h_pushed: f64,
    sync_status: String,
    sync_timer: bool,
    syncing: bool,
    remote_tabs: Value,
    filter: Option<String>,
    /// history removed here (or heard of from the server): {url, time, at, del, sent}, history-del.json
    hdel: Vec<Value>,
    /// the password vault, and how its last sync went ({state, message})
    vault: vault::Vault,
    vault_sync: Value,
    vault_ver: Value,
    vault_hash: String,
    /// the login form / save bubble state (Electron's pwPending, pwField, ...)
    pw: pw::PwState,
    /// home network mode (proxy port, on/off, set up)
    home: homenet::Home,
    /// self-update: what the release offers
    upd: update::UpdState,
    /// which overlay.html "pw" view is open (fill / save / unlock)
    pw_view: String,
    /// a short message in the status bar ("Password saved ✓")
    status_text: String,
    status_gen: u32,
    /// the search engine picked on the address bar for the next search only
    engine_temp: Option<String>,
}

pub struct Br {
    win: Window,
    tabs_v: WebView,
    tool_v: WebView,
    status_v: WebView,
    overlay_v: WebView,
    ctx: WebContext,
    pctx: WebContext,
    proxy: EventLoopProxy<Ev>,
    tabs: Vec<Tab>,
    active: u32,
    next: u32,
    settings: Value,
    bookmarks: Vec<Value>,
    history: Vec<Value>,
    downloads: Vec<Value>,
    closed: Vec<String>,
    themes: Vec<Value>,
    root: PathBuf,
    data: PathBuf,
    mode: Option<String>,
    overlay_rect: (f64, f64, f64, f64),
    suggest: Vec<Value>,
    sel: i64,
    typed: String,
    push_pending: Vec<u32>,
    save_pending: bool,
    dl_next: u64,
    menu: Option<muda::Menu>,
    /// the lock screen (lock.html over the whole window), made on first use
    lock_v: Option<WebView>,
    /// our own title bar (no Windows frame); appearance.nativeTitleBar turns the frame back on
    frameless: bool,
    x: Ext,
    /// this window's number (1 = the first); the other windows wait in `others` (wins.rs)
    wid: u32,
    others: Vec<wins::WinPart>,
    next_wid: u32,
}

pub type B = Rc<RefCell<Br>>;

/// Things that happen inside the web views, delivered to the main loop.
pub enum Ev {
    #[allow(dead_code)]
    Tick,
    Ipc { src: String, uri: String, body: String },
    Title { tab: u32, title: String },
    Load { src: String, started: bool, url: String },
    Open { url: String, opener: u32 },
    Proto { uri: String, resp: RequestAsyncResponder },
    DlStart { url: String, path: PathBuf },
    #[allow(dead_code)]
    DlDone { url: String, path: Option<PathBuf>, ok: bool },
    #[allow(dead_code)]
    DlProgress { path: String, received: i64, total: i64, state: String },
    Menu(String),
    /// our turn to run timers / held-back events (see the event loop)
    Wake,
    /// another start of this profile handed over its command line
    Remote(Vec<String>),
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ---------------------------------------------------------------- files and settings

fn find_root() -> PathBuf {
    let mut c: Vec<PathBuf> = vec![];
    if let Ok(p) = std::env::var("MBROWSER_ASSETS") {
        c.push(PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            c.push(d.join("app"));
            c.push(d.to_path_buf());
            c.push(d.join("../.."));
            c.push(d.join("../../.."));
        }
    }
    if let Ok(d) = std::env::current_dir() {
        c.push(d.clone());
        c.push(d.join(".."));
    }
    for p in c {
        if p.join("ui.html").exists() {
            return p.canonicalize().map(strip_verbatim).unwrap_or(p);
        }
    }
    PathBuf::from(".")
}

/// Windows' canonicalize gives \\?\C:\...; keep plain paths
pub fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy().to_string();
    match s.strip_prefix(r"\\?\") {
        Some(r) => PathBuf::from(r),
        None => p,
    }
}

/// %APPDATA% on Windows, ~/.config elsewhere
pub fn config_base() -> PathBuf {
    if cfg!(windows) {
        if let Ok(a) = std::env::var("APPDATA") {
            return PathBuf::from(a);
        }
    }
    std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_else(|_| ".".into())).join(".config"))
}

fn data_dir() -> PathBuf {
    let d = extra::profile_dir(&extra::profile_id());
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn read_json(p: &std::path::Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

/// Written to `<name>.tmp` and renamed over the old file, so a crash or a kill mid-write can't leave a
/// cut-off file (a broken settings.json meant defaults on the next start, and sync brought back
/// everything but the computer-only settings such as the download folder).
pub fn write_json(p: &std::path::Path, v: &Value) {
    let mut tmp = p.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if std::fs::write(&tmp, v.to_string()).is_ok() && std::fs::rename(&tmp, p).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::write(p, v.to_string());
}

pub fn merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(bv) if bv.is_object() && v.is_object() => merge(bv, v),
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, o) => *b = o.clone(),
    }
}

pub fn set_path(root: &mut Value, path: &str, val: Value) {
    let mut cur = root;
    let parts: Vec<&str> = path.split('.').collect();
    for (i, p) in parts.iter().enumerate() {
        if !cur.is_object() {
            *cur = Value::Object(Map::new());
        }
        let m = cur.as_object_mut().unwrap();
        if i == parts.len() - 1 {
            m.insert(p.to_string(), val);
            return;
        }
        cur = m.entry(p.to_string()).or_insert_with(|| Value::Object(Map::new()));
    }
}

pub fn s_str(s: &Value, path: &str) -> String {
    let mut c = s;
    for p in path.split('.') {
        c = &c[p];
    }
    c.as_str().unwrap_or("").to_string()
}

pub fn s_bool(s: &Value, path: &str, dflt: bool) -> bool {
    let mut c = s;
    for p in path.split('.') {
        c = &c[p];
    }
    c.as_bool().unwrap_or(dflt)
}

// ---------------------------------------------------------------- saving
//
// The profile files are written by one writer thread, in the order they were handed over, and only when their
// text changed since the last write. Writing everything on the interface thread after every page (2.5 MB of
// history at 20,000 entries) held the window for 20-50 ms each time.

enum WriteJob {
    Files(Vec<(PathBuf, String)>),
    /// answered once every job before it is written
    Flush(std::sync::mpsc::Sender<()>),
}

/// Hash of the text last written to each file.
static WRITTEN: Mutex<Option<std::collections::HashMap<PathBuf, u64>>> = Mutex::new(None);

fn text_hash(t: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

/// Same as write_json: `<name>.tmp`, then renamed over the old file.
fn write_text(p: &std::path::Path, text: &str) -> bool {
    let mut tmp = p.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, p).is_ok() {
        return true;
    }
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(p, text).is_ok()
}

fn writer() -> std::sync::mpsc::Sender<WriteJob> {
    static TX: std::sync::OnceLock<Mutex<std::sync::mpsc::Sender<WriteJob>>> = std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<WriteJob>();
        std::thread::spawn(move || {
            for job in rx {
                match job {
                    WriteJob::Files(files) => {
                        for (p, text) in files {
                            if write_text(&p, &text) {
                                WRITTEN.lock().unwrap().get_or_insert_with(Default::default).insert(p, text_hash(&text));
                            }
                        }
                    }
                    WriteJob::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        Mutex::new(tx)
    })
    .lock()
    .unwrap()
    .clone()
}

/// Hand files to the writer thread (those whose text is what was last written are skipped). With `wait`, returns
/// once they and everything handed over before them are on disk.
pub fn write_files(files: Vec<(PathBuf, String)>, wait: bool) {
    let files: Vec<(PathBuf, String)> = {
        let w = WRITTEN.lock().unwrap();
        files.into_iter().filter(|(p, t)| w.as_ref().and_then(|m| m.get(p)) != Some(&text_hash(t))).collect()
    };
    let tx = writer();
    if !files.is_empty() {
        let _ = tx.send(WriteJob::Files(files));
    }
    if wait {
        let (dtx, drx) = std::sync::mpsc::channel();
        if tx.send(WriteJob::Flush(dtx)).is_ok() {
            let _ = drx.recv_timeout(Duration::from_secs(10));
        }
    }
}

/// Save everything now (before quitting, restarting, closing a window).
fn save_all(br: &Br) {
    note_dl_prefs(&br.settings);
    write_files(state_files(br), true);
}

fn state_files(br: &Br) -> Vec<(PathBuf, String)> {
    let mut out = vec![];
    let mut put = |name: &str, text: String| out.push((br.data.join(name), text));
    put("settings.json", br.settings.to_string());
    let h = br.history.len().saturating_sub(20000);
    put("history.json", serde_json::to_string(&br.history[h..]).unwrap_or_default());
    // every window: session.json `windows[].tabs`, and `tabs` = the first window (older builds read that)
    let mut windows: Vec<Value> = vec![];
    let mut cur_w = 0u32;
    for (w, t) in wins::all_tabs(br) {
        if t.private || !is_web(&t.url) {
            continue;
        }
        if windows.is_empty() || w != cur_w {
            windows.push(json!({"tabs": []}));
            cur_w = w;
        }
        if let Some(a) = windows.last_mut().and_then(|x| x["tabs"].as_array_mut()) {
            a.push(json!({"url": t.url, "pinned": t.pinned, "title": t.custom, "group": t.group, "name": t.title}));
        }
    }
    // written even when nothing is left (only a speed dial open), so the next start does not bring back tabs that
    // were closed
    let first = windows.first().map(|w| w["tabs"].clone()).unwrap_or(json!([]));
    put("session.json", json!({"tabs": first, "windows": windows}).to_string());
    out.extend(data::files(br));
    out
}

pub fn schedule_save(b: &B) {
    if let Ok(br) = b.try_borrow() {
        note_dl_prefs(&br.settings);
    }
    if b.borrow().save_pending {
        return;
    }
    b.borrow_mut().save_pending = true;
    let b = b.clone();
    glib::timeout_add_local_once(Duration::from_secs(2), move || {
        b.borrow_mut().save_pending = false;
        // only the text is made here; the writing happens on the writer thread
        let files = state_files(&b.borrow());
        write_files(files, false);
    });
}

// ---------------------------------------------------------------- address handling

pub fn is_scheme_url(t: &str) -> bool {
    match t.find("://") {
        Some(i) if i > 0 => t[..i].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) && t.chars().next().is_some_and(|c| c.is_ascii_alphabetic()),
        _ => false,
    }
}

fn host_port(t: &str) -> bool {
    // name:1234 or name:1234/path
    if let Some((h, rest)) = t.split_once(':') {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let after = &rest[digits.len()..];
        return !h.is_empty()
            && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
            && (2..=5).contains(&digits.len())
            && (after.is_empty() || after.starts_with('/'));
    }
    false
}

fn looks_like_domain(t: &str) -> bool {
    if t.contains(char::is_whitespace) {
        return false;
    }
    let head = t.split(['/', '?', '#']).next().unwrap_or("");
    let head = head.split(':').next().unwrap_or("");
    if !head.contains('.') || head.starts_with('.') || head.ends_with('.') {
        return false;
    }
    head.rsplit('.').next().is_some_and(|l| l.len() >= 2)
}

fn is_local_host(h: &str) -> bool {
    h == "localhost" || h.ends_with(".local") || h.ends_with(".lan") || h.starts_with("192.168.") || h.starts_with("10.") || h.starts_with("127.") || h.starts_with("172.16.")
}

pub fn pct(s: &str) -> String {
    let mut q = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => q.push(b as char),
            b' ' => q.push('+'),
            _ => q.push_str(&format!("%{b:02X}")),
        }
    }
    q
}

fn engine(s: &Value, nick: Option<&str>) -> Value {
    let list = s["search"]["engines"].as_array().cloned().unwrap_or_default();
    if let Some(n) = nick {
        if let Some(e) = list.iter().find(|e| e["nick"].as_str() == Some(n)) {
            return e.clone();
        }
    }
    let id = s["search"]["default"].as_str().unwrap_or("ddg");
    list.iter().find(|e| e["id"].as_str() == Some(id)).or(list.first()).cloned().unwrap_or(json!({"id":"ddg","name":"DuckDuckGo","url":"https://duckduckgo.com/?q=%s"}))
}

fn search_url(e: &Value, q: &str) -> String {
    e["url"].as_str().unwrap_or("https://duckduckgo.com/?q=%s").replace("%s", &pct(q))
}

pub fn normalize(s: &Value, input: &str) -> String {
    let t = input.trim();
    if t.is_empty() {
        return s_str(s, "general.homepage");
    }
    if t.starts_with("about:blank") || t.starts_with("view-source:") || is_scheme_url(t) {
        return t.to_string();
    }
    if host_port(t) {
        return format!("http://{t}");
    }
    let low = t.to_lowercase();
    if low == "localhost" || low.starts_with("localhost:") || low.starts_with("localhost/") || looks_like_domain(t) {
        let host = t.split(['/', '?', '#']).next().unwrap_or("").split(':').next().unwrap_or("").to_lowercase();
        return format!("{}{}", if is_local_host(&host) { "http://" } else { "https://" }, t);
    }
    if let Some((first, rest)) = t.split_once(' ') {
        let e = engine(s, Some(first));
        if e["nick"].as_str() == Some(first) {
            return search_url(&e, rest.trim());
        }
    }
    search_url(&engine(s, None), t)
}

pub fn host_of(url: &str) -> String {
    url.split("://").nth(1).unwrap_or("").split(['/', '?', '#']).next().unwrap_or("").to_string()
}

pub fn is_web(u: &str) -> bool {
    u.starts_with("http://") || u.starts_with("https://")
}

// ---------------------------------------------------------------- page scripts and the my:// scheme

/// The `require('electron')` stand-in, then the preload (only on my:// pages for tabs).
fn shim(src: &str, preload: &str, chrome: bool) -> String {
    let pre = rewrite_text(preload)
        .replace("location.protocol === 'my:'", "(__mbMy)")
        .replace("(location.protocol === 'http:' || location.protocol === 'https:')", "(__mbWeb)")
        .replace("/^https?:$/.test(location.protocol)", "(__mbWeb)");
    let gate = if chrome { "true" } else { "(__mbMy||__mbWeb)" };
    format!(
        r#"(function(){{
var __mbMy=location.href.indexOf({prefix:?})===0,__mbWeb=/^https?:$/.test(location.protocol)&&!__mbMy;
if(!({gate}))return;
if(window.__mbshim)return;window.__mbshim=1;
var SRC={src:?},L={{}},P={{}},sub=window!==window.top,n=sub?Math.floor(Math.random()*1e9):0;
function post(o){{window.__mbpost(o)}}
function fwd(o){{document.querySelectorAll('iframe').forEach(function(f){{var u=f.src||'';if(u.indexOf({prefix:?})!==0)return;try{{f.contentWindow.postMessage(o,{win}?new URL(u).origin:'*')}}catch(e){{}}}})}}
var ipcRenderer={{
 send:function(ch){{post({{k:'s',ch:ch,a:Array.prototype.slice.call(arguments,1),src:SRC}})}},
 sendSync:function(){{return null}},
 invoke:function(ch){{var a=Array.prototype.slice.call(arguments,1);return new Promise(function(r){{var i=++n;P[i]=r;post({{k:'i',id:i,ch:ch,a:a,src:SRC}})}})}},
 on:function(ch,cb){{(L[ch]=L[ch]||[]).push(cb)}},
 removeAllListeners:function(ch){{delete L[ch]}}
}};
var webFrame={{insertCSS:function(){{}},executeJavaScript:function(){{}},setZoomFactor:function(){{}}}};
var process={{argv:[],platform:{platform:?},versions:{{chrome:'130.0.0.0'}},getSystemVersion:function(){{return '10.0.0'}}}};
function emit(ch,args){{(L[ch]||[]).forEach(function(f){{try{{f.apply(null,[{{}}].concat(args))}}catch(e){{console.error(e)}}}});fwd({{__mbemit:ch,args:args}})}}
function res(i,v){{var r=P[i];if(r){{delete P[i];r(v)}}else fwd({{__mbres:i,v:v}})}}
// my:// pages in an iframe (Settings > Profiles, Passwords, Import): WebView2 gives frames no ipc, so their
// calls go up through the top page (__mbpost) and the answers come back down here
if(sub)window.addEventListener('message',function(e){{if(e.source!==window.parent||!e.data)return;var d=e.data;if('__mbres' in d)res(d.__mbres,d.v);else if('__mbemit' in d)emit(d.__mbemit,d.args)}});
else{{window.__emit=emit;window.__res=res}}
{drag}
function require(){{return {{contextBridge:{{exposeInMainWorld:function(k,o){{window[k]=o}}}},ipcRenderer:ipcRenderer,webFrame:webFrame}}}}
(function(){{
{pre}
}})();
}})();"#,
        prefix = engine_prefix(),
        drag = if chrome { DRAG_JS } else { "" },
        win = cfg!(windows),
        platform = if cfg!(windows) { "win32" } else { "linux" },
    )
}

/// Our own title bar: a press on a drag area of ui.html (`-webkit-app-region: drag`, or the empty tab strip
/// where the engine does not know that property) moves the window; a double click maximises (ui.html).
const DRAG_JS: &str = r#"document.addEventListener('mousedown',function(e){
if(e.button!==0||e.detail>1||!document.body.classList.contains('frameless'))return;
for(var el=e.target;el&&el.nodeType===1;el=el.parentElement){
 var r='';try{var cs=getComputedStyle(el);r=cs.getPropertyValue('-webkit-app-region')||cs.getPropertyValue('app-region')||''}catch(x){}
 if(r==='no-drag'||el.matches('button,input,a,select,textarea,.tab,#urlwrap'))return;
 if(r==='drag'||el.id==='tabs'||el.id==='winbar'){window.__mbpost({k:'s',ch:'win:drag',a:[],src:'chrome'});return}
}},true);"#;

/// Keyboard shortcuts (the web view has the keyboard, not the window) and the link under the pointer.
/// `__mbpost` sends to the program: from a sub-frame through its parent (same origin only), as WebView2
/// gives frames no ipc.
fn keys_script() -> String {
    r#"(function(){
if(window.__mbkeys)return;window.__mbkeys=1;
var sub=window!==window.top,PRE=%PRE%,my=location.href.indexOf(PRE)===0;
function myOrigin(o){return o.indexOf(PRE)===0||(%NULLOK%&&o==='null')}
// a my:// page in a frame talks to the program through its my:// parent (other hosts, so any my:// origin);
// a web page's frame only through a parent of its own origin
Object.defineProperty(window,'__mbpost',{value:function(o){try{if(sub)window.parent.postMessage({__mbreq:o},my?'*':location.origin);else window.ipc.postMessage(JSON.stringify(o))}catch(e){}}});
window.addEventListener('message',function(e){if(!e.data||!e.data.__mbreq)return;if(!(e.origin===location.origin||(my&&myOrigin(e.origin))))return;for(var k=0;k<window.frames.length;k++){if(window.frames[k]===e.source){window.__mbpost(e.data.__mbreq);return}}});
function post(o){window.__mbpost(o)}
window.addEventListener('error',function(e){post({k:'err',m:String(e.message)+' @'+e.filename+':'+e.lineno})});
window.addEventListener('unhandledrejection',function(e){post({k:'err',m:'rejection '+String(e.reason&&(e.reason.stack||e.reason))})});
var OURS=/^(c:[tnwlrfdhjkpou0=+,\-]|cs:[tnpbdeojal]|c:Tab|cs:Tab|c:PageUp|c:PageDown|a:ArrowLeft|a:ArrowRight|a:Home|F5|F6|F11|F12|Escape|c:F5)$/;
window.addEventListener('keydown',function(e){
 var k=e.key.length===1?e.key.toLowerCase():e.key;
 var p=(e.ctrlKey||e.metaKey?'c':'')+(e.shiftKey&&(e.ctrlKey||e.metaKey)?'s':'')+(e.altKey?'a':'');
 var id=(p?p+':':'')+k;
 if(!OURS.test(id))return;
 if(k==='Escape'){post({k:'key',key:id});return;}
 e.preventDefault();e.stopPropagation();post({k:'key',key:id});
},true);
var last='';
document.addEventListener('mouseover',function(e){var a=e.target&&e.target.closest&&e.target.closest('a[href]');var u=a?a.href:'';if(u!==last){last=u;post({k:'hover',u:u})}},true);
// a middle- or Ctrl+click on a link: say so before WebView2 asks for the new window, so its tab opens in the
// background or foreground as tabs.middleClick says (Shift does the other)
if(!my&&!sub){var lk=function(e,mid){if(!e.isTrusted)return;if(mid?e.button!==1:(e.button!==0||!(e.ctrlKey||e.metaKey)))return;var p=e.composedPath?e.composedPath():[e.target],a=null;for(var i=0;i<p.length;i++){if(p[i].tagName&&/^(A|AREA)$/.test(p[i].tagName)&&p[i].href){a=p[i];break}}if(!a||!/^https?:/i.test(a.href))return;post({k:'lnk',s:e.shiftKey?1:0})};
window.addEventListener('auxclick',function(e){lk(e,1)},true);window.addEventListener('click',function(e){lk(e,0)},true);}
})();"#
        .replace("%PRE%", &json!(engine_prefix()).to_string())
        // WebKitGTK gives custom-scheme pages an opaque origin
        .replace("%NULLOK%", if cfg!(windows) { "false" } else { "true" })
}

/// my:// links inside the served pages, as the engine knows them
fn rewrite_text(s: &str) -> String {
    s.replace("my://", engine_prefix())
}

fn mime_of(p: &str) -> &'static str {
    match p.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css",
        "js" => "text/javascript",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "json" => "application/json",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

const PAGES: &[&str] = &[
    "bookmarks", "profiles", "import", "passwords", "history", "panel", "error", "start", "settings", "library", "downloads",
    "welcome", "addprofile", "notes", "server-admin",
];

fn theme_css(br: &Br) -> String {
    let t = theme_vars(br);
    let mut vars = String::new();
    for k in ["bg", "tab", "active", "fg", "muted", "line", "accent", "onaccent"] {
        vars.push_str(&format!("--{k}:{};", t[k].as_str().unwrap_or("#000")));
    }
    format!(":root{{{vars}color-scheme:{}}}", if t["dark"].as_bool().unwrap_or(true) { "dark" } else { "light" })
}

fn serve_my(b: &B, uri: &str) -> (Vec<u8>, &'static str) {
    let rest = uri.trim_start_matches("my://");
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let host = host.split(['?', '#']).next().unwrap_or("");
    let path = path.split(['?', '#']).next().unwrap_or("/");
    let br = b.borrow();
    let root = br.root.clone();
    let read = |p: PathBuf| std::fs::read(p).ok();
    let nf = (b"Not found".to_vec(), "text/plain");
    if path.contains("..") {
        return nf;
    }
    let text = |d: Vec<u8>, m: &'static str| (rewrite_text(&String::from_utf8_lossy(&d)).into_bytes(), m);
    match host {
        "chrome" => {
            let f = path.trim_start_matches('/');
            if matches!(f, "ui.html" | "overlay.html" | "resizer.html" | "gate.html" | "lock.html") {
                if let Some(d) = read(root.join(f)) {
                    return text(d, "text/html; charset=utf-8");
                }
            }
            nf
        }
        "assets" => {
            if path == "/theme.css" {
                return (theme_css(&br).into_bytes(), "text/css");
            }
            if path == "/common.css" {
                return read(root.join("pages/common.css")).map(|d| text(d, "text/css")).unwrap_or(nf);
            }
            if path == "/logo.png" {
                // the program icon (appearance.icon, white m by default); white ones would vanish on light themes, so blue there
                let mut kind = s_str(&br.settings, "appearance.icon");
                if !theme_vars(&br)["dark"].as_bool().unwrap_or(true) {
                    kind = match kind.as_str() { "white" => "blue".into(), "white-m" => "blue-m".into(), _ => kind };
                }
                let f = if kind.is_empty() || kind == "classic" { "assets/icon.png".to_string() } else { format!("assets/icons/{kind}-128.png") };
                return read(root.join(&f)).or_else(|| read(root.join("assets/icon.png"))).map(|d| (d, "image/png")).unwrap_or(nf);
            }
            if let Some(n) = path.strip_prefix("/icon/") {
                let n = n.trim_end_matches(".png");
                for f in [format!("assets/icons/{n}-128.png"), format!("assets/icons/{n}.png"), "assets/icon.png".to_string()] {
                    if let Some(d) = read(root.join(f)) {
                        return (d, "image/png");
                    }
                }
            }
            let f = path.trim_start_matches('/');
            if !f.is_empty() && !f.contains('/') {
                if let Some(d) = read(root.join("assets").join(f)) {
                    let m = mime_of(f);
                    return if m.starts_with("text") { text(d, m) } else { (d, m) };
                }
            }
            nf
        }
        "wallpaper" => {
            let id = path.trim_start_matches('/');
            drop(br);
            wallpaper::serve(b, &root, id).unwrap_or(nf)
        }
        h if PAGES.contains(&h) => read(root.join(format!("pages/{h}.html"))).map(|d| text(d, "text/html; charset=utf-8")).unwrap_or(nf),
        _ => nf,
    }
}

fn answer_proto(b: &B, uri: &str, resp: RequestAsyncResponder) {
    let u = from_engine(uri);
    if u.starts_with("my://dialicon") {
        return thumbs::dialicon(b, &u, resp);
    }
    if u.starts_with("my://thumb/") {
        let d = thumbs::serve_thumb(b, &u);
        let r = match d {
            Some(d) => http::Response::builder().status(200).header("Content-Type", "image/jpeg").header("Access-Control-Allow-Origin", "*").header("Cache-Control", "no-store").body(d),
            None => http::Response::builder().status(404).header("Access-Control-Allow-Origin", "*").body(vec![]),
        };
        return resp.respond(r.unwrap_or_else(|_| http::Response::new(vec![])));
    }
    let (data, mime) = serve_my(b, &u);
    let status = if data == b"Not found" { 404 } else { 200 };
    let r = http::Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Access-Control-Allow-Origin", "*")
        .header("Cache-Control", "no-store")
        .body(data)
        .unwrap_or_else(|_| http::Response::new(vec![]));
    resp.respond(r);
}

// ---------------------------------------------------------------- theme and state

fn on_color(hex: &str) -> &'static str {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 {
        return "#000000";
    }
    let n = u32::from_str_radix(h, 16).unwrap_or(0);
    let (r, g, b) = (((n >> 16) & 255) as f64, ((n >> 8) & 255) as f64, (n & 255) as f64);
    if 0.299 * r + 0.587 * g + 0.114 * b > 150.0 {
        "#000000"
    } else {
        "#ffffff"
    }
}

fn theme_vars(br: &Br) -> Value {
    let id = s_str(&br.settings, "appearance.themeId");
    let custom = br.settings["appearance"]["customThemes"].as_array().cloned().unwrap_or_default();
    let want = if id == "system" || id.is_empty() { "mbrowser".to_string() } else { id };
    let t = br.themes.iter().chain(custom.iter()).find(|t| t["id"].as_str() == Some(&want)).or(br.themes.first()).cloned().unwrap_or(json!({}));
    let ov = s_str(&br.settings, "appearance.accentOverride");
    let accent = if ov.starts_with('#') && ov.len() == 7 { ov } else { t["accent"].as_str().unwrap_or("#5b8cff").to_string() };
    json!({
        "bg": t["bg"], "tab": t["tab"], "active": t["active"], "fg": t["fg"], "muted": t["muted"], "line": t["line"],
        "accent": accent, "onaccent": on_color(&accent), "dark": t["dark"].as_bool().unwrap_or(true)
    })
}

fn favicon_of(url: &str) -> Value {
    if is_web(url) {
        let scheme = if url.starts_with("https") { "https" } else { "http" };
        json!(format!("{scheme}://{}/favicon.ico", host_of(url)))
    } else {
        Value::Null
    }
}

fn logins_state(br: &Br, t: Option<&Tab>) -> Value {
    let Some(t) = t else { return Value::Null };
    if !br.x.vault.exists() || !is_web(&t.url) {
        return Value::Null;
    }
    let unlocked = br.x.vault.unlocked();
    let count = if unlocked { vault::origin_of(&t.url).map(|o| json!(br.x.vault.find_by_origin(&o).len())).unwrap_or(Value::Null) } else { Value::Null };
    json!({"form": br.x.pw.has(t.id), "count": count, "locked": !unlocked})
}

/// A short message in the status bar.
pub fn flash_status(b: &B, msg: &str) {
    let gen = {
        let mut br = b.borrow_mut();
        br.x.status_text = msg.to_string();
        br.x.status_gen += 1;
        br.x.status_gen
    };
    push(b);
    let b2 = b.clone();
    glib::timeout_add_local_once(Duration::from_secs(4), move || {
        if b2.borrow().x.status_gen == gen {
            b2.borrow_mut().x.status_text.clear();
            push(&b2);
        }
    });
}

/// Settings > Privacy > Clear browsing data: cookies and caches of the web engine.
pub fn clear_web_data(b: &B, what: &str) {
    if matches!(what, "cookies" | "cache" | "all") {
        let views: Vec<WebView> = b.borrow().tabs.iter().filter_map(|t| t.view.clone()).collect();
        if let Some(v) = views.first() {
            // "cache" must leave cookies and logins alone, so only the profile's chosen kinds go
            #[cfg(windows)]
            if clear_kinds(v, what) {
                return;
            }
            #[cfg(not(windows))]
            if what == "cache" {
                return; // wry offers no cache-only clear on WebKitGTK (Linux test build)
            }
            let _ = v.clear_all_browsing_data();
        }
    }
}

/// WebView2 profile ClearBrowsingData: cache = disk cache only, cookies = site data, all = everything.
#[cfg(windows)]
fn clear_kinds(v: &WebView, what: &str) -> bool {
    use webview2_com::ClearBrowsingDataCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;
    use wry::WebViewExtWindows;
    let kinds = match what {
        "cache" => COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE,
        "cookies" => COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE,
        _ => COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE,
    };
    unsafe {
        let Ok(core) = v.controller().CoreWebView2() else { return false };
        let Ok(core13) = core.cast::<ICoreWebView2_13>() else { return false };
        let Ok(profile) = core13.Profile() else { return false };
        let Ok(p2) = profile.cast::<ICoreWebView2Profile2>() else { return false };
        let w = what.to_string();
        let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |r| {
            dl::log(&format!("clear data {w}: {:?}", r));
            Ok(())
        }));
        p2.ClearBrowsingData(kinds, &handler).is_ok()
    }
}

/// Tell open my:// pages that settings changed (start pages follow wallpaper changes).
pub fn notify_pages(b: &B, p: &str) {
    if !p.is_empty() && !(p.starts_with("appearance") || p.starts_with("startPage.wallpaper") || p == "startPage") {
        return;
    }
    let views: Vec<WebView> = wins::all_tabs(&b.borrow()).into_iter().filter(|(_, t)| t.url.starts_with("my:")).filter_map(|(_, t)| t.view.clone()).collect();
    for v in views {
        emit(&v, "settings:changed", json!([p]));
    }
}

/// The profile's name, colour and picture sync as the settings group profileMeta.
pub fn apply_profile_meta(b: &B, applied: bool) {
    let id = extra::profile_id();
    if !applied {
        return;
    }
    let m = b.borrow().settings["profileMeta"].clone();
    let mut o = json!({});
    if let Some(c) = m["color"].as_str().filter(|c| !c.is_empty()) {
        o["color"] = json!(c);
    }
    if let Some(a) = m["avatar"].as_str() {
        o["avatar"] = json!(a);
    }
    if o.as_object().is_some_and(|x| !x.is_empty()) {
        let _ = extra::invoke(b, "profiles:update", &[json!(id), o]);
    }
}

/// The profile button: this profile's name, colour and picture, and how many there are.
fn profile_state() -> Value {
    let id = extra::profile_id();
    let reg = extra::load_profiles();
    let list = reg["profiles"].as_array().cloned().unwrap_or_default();
    let p = lock::public(&list.iter().find(|p| p["id"].as_str() == Some(id.as_str())).cloned().unwrap_or(json!({"id": id})));
    json!({"id": id, "name": p["name"], "color": p["color"], "avatar": p["avatar"], "count": list.len()})
}

fn build_state(br: &Br) -> Value {
    let act = br.tabs.iter().find(|t| t.id == br.active);
    let url = act.map(|t| t.url.clone()).unwrap_or_default();
    let security = if is_web(&url) {
        if url.starts_with("https") { json!({"level":"secure","label":""}) } else { json!({"level":"insecure","label":"Not secure"}) }
    } else {
        json!({"level":"internal","label":""})
    };
    let bookmarked = br.bookmarks.iter().any(|b| b["url"].as_str() == Some(&url) && !b["deleted"].as_bool().unwrap_or(false));
    let e = match &br.x.engine_temp {
        Some(id) => br.settings["search"]["engines"].as_array().and_then(|l| l.iter().find(|x| x["id"].as_str() == Some(id)).cloned()).unwrap_or_else(|| engine(&br.settings, None)),
        None => engine(&br.settings, None),
    };
    let origin = {
        let u = e["url"].as_str().unwrap_or("").replace("%s", "x");
        let scheme = u.split("://").next().unwrap_or("https");
        format!("{scheme}://{}", host_of(&u))
    };
    let tabs: Vec<Value> = br
        .tabs
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "title": t.custom.clone().unwrap_or_else(|| if t.title.is_empty() { if t.url.starts_with("my://start") { "New Tab".to_string() } else { t.url.clone() } } else { t.title.clone() }),
                "renamed": t.custom.is_some(),
                "favicon": favicon_of(&t.url),
                "pinned": t.pinned,
                "group": t.group,
                "inSplit": false,
                "private": t.private,
                "audible": false,
                "muted": t.muted,
                "loading": t.loading,
            })
        })
        .collect();
    let dls: Vec<Value> = br.downloads.iter().rev().take(5).cloned().collect();
    let shown = if url.starts_with("my://start") { String::new() } else { url.clone() };
    let site_ok = {
        let k = extra::site_key(&url);
        !k.is_empty() && extra::site_allowed(&br.settings, &k)
    };
    let mut st = json!({
        "activeId": br.active,
        "url": url,
        "shown": shown,
        "canBack": act.is_some_and(|t| t.view.as_ref().is_some_and(|v| v.can_go_back().unwrap_or(false)) || !t.vback.is_empty()),
        "canForward": act.is_some_and(|t| t.view.as_ref().is_some_and(|v| v.can_go_forward().unwrap_or(false)) || (!t.vfwd.is_empty() && !t.view.as_ref().is_some_and(|v| v.can_go_back().unwrap_or(false)))),
        "bookmarked": bookmarked,
        "tabBar": s_str(&br.settings, "appearance.tabBar"),
        "security": security,
        "frameless": br.frameless,
        "logins": logins_state(br, act),
        "profile": profile_state(),
        "maximized": br.win.is_maximized(),
        "zoom": act.map_or(100, |t| (t.zoom * 100.0).round() as i64),
        "statusText": br.x.status_text,
        "hover": act.map(|t| t.hover.clone()).unwrap_or_default(),
        "loading": act.is_some_and(|t| t.loading),
        "tabCount": br.tabs.len(),
        "wheelScrollTabs": s_bool(&br.settings, "tabs.wheelScrolls", true),
        "clickTabScrollsTop": true,
        "toolbarButtons": br.settings["appearance"]["toolbar"],
        "engine": {"name": e["name"], "origin": origin},
        "detectedLang": "",
        "systemLang": "en",
        "defaultBarVisible": false,
        "bmBar": Value::Null,
        "translateBarVisible": false,
        "theme": theme_vars(br),
        "blocked": 0,
        "blockerOn": s_bool(&br.settings, "privacy.blockTrackers", true),
        "home": {"avail": br.x.home.active || br.x.home.ready || s_bool(&br.settings, "general.homeNetwork", false), "on": br.x.home.active, "ready": br.x.home.ready},
        "reader": {"avail": act.is_some_and(|t| t.readable), "on": act.is_some_and(|t| t.reader_on)},
        "exts": [],
        "siteAllowed": site_ok,
        "private": act.is_some_and(|t| t.private),
        "downloadCount": br.downloads.len(),
        "downloads": dls,
        "fxOverlay": true,
        "pointerTabDrag": true,
        "dlPanel": true,
        "multiWindow": true,
        "tabs": tabs,
    });
    // the sync server's own page, for the status-bar shortcut
    st["dashUrl"] = json!(s_str(&br.settings, "sync.server").trim_end_matches('/'));
    st
}

pub fn emit(v: &WebView, ch: &str, args: Value) {
    let js = format!("window.__emit&&window.__emit({},{});", json!(ch), args);
    v.run_js(&js);
}

fn push_now(b: &B) {
    let (state, views, title) = {
        let br = b.borrow();
        let t = br.tabs.iter().find(|t| t.id == br.active).map(|t| t.title.clone()).unwrap_or_default();
        (build_state(&br), vec![br.tabs_v.clone(), br.tool_v.clone(), br.status_v.clone(), br.overlay_v.clone()], t)
    };
    for v in views {
        emit(&v, "state", json!([state]));
    }
    b.borrow().win.set_title(&if title.is_empty() { "mbrowser".to_string() } else { format!("{title} – mbrowser") });
}

pub fn push(b: &B) {
    let first = {
        let mut br = b.borrow_mut();
        let w = br.wid;
        if br.push_pending.contains(&w) {
            return;
        }
        br.push_pending.push(w);
        br.push_pending.len() == 1
    };
    if !first {
        return;
    }
    let b = b.clone();
    glib::timeout_add_local_once(Duration::from_millis(40), move || {
        let wins: Vec<u32> = std::mem::take(&mut b.borrow_mut().push_pending);
        for w in wins {
            wins::in_win(&b, w, || push_now(&b));
        }
    });
}

// ---------------------------------------------------------------- layout

fn size(b: &B) -> (f64, f64) {
    let br = b.borrow();
    let s: LogicalSize<f64> = br.win.inner_size().to_logical(br.win.scale_factor());
    (s.width.max(400.0), s.height.max(300.0))
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { position: LogicalPosition::new(x, y).into(), size: LogicalSize::new(w.max(1.0), h.max(1.0)).into() }
}

pub fn full_rect(b: &B) -> Rect {
    let (w, h) = size(b);
    rect(0.0, 0.0, w, h)
}

fn page_rect(b: &B) -> Rect {
    let (w, h) = size(b);
    rect(0.0, TAB_H + TOOL_H, w, h - TAB_H - TOOL_H - STATUS_H)
}

fn layout(b: &B) {
    let (w, h) = size(b);
    let br = b.borrow();
    let _ = br.tabs_v.set_bounds(rect(0.0, 0.0, w, TAB_H));
    let _ = br.tool_v.set_bounds(rect(0.0, TAB_H, w, TOOL_H));
    let _ = br.status_v.set_bounds(rect(0.0, h - STATUS_H, w, STATUS_H));
    let pr = rect(0.0, TAB_H + TOOL_H, w, h - TAB_H - TOOL_H - STATUS_H);
    for v in br.tabs.iter().filter_map(|t| t.view.as_ref()) {
        let _ = v.set_bounds(pr);
    }
    if let Some(v) = &br.lock_v {
        let _ = v.set_bounds(rect(0.0, 0.0, w, h));
    }
}

/// The overlay goes above the page views (they are created later, so they would otherwise cover it).
fn raise(v: &wry::WebView) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
        use wry::WebViewExtWindows;
        unsafe {
            let _ = SetWindowPos(v.hwnd(), Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    #[cfg(target_os = "linux")]
    {
        // test builds: last child of the GtkFixed draws on top
        use gtk::prelude::*;
        use wry::WebViewExtUnix;
        let w = v.webview();
        if let Some(fx) = w.parent().and_then(|p| p.downcast::<gtk::Fixed>().ok()) {
            let (x, y) = (fx.child_x(&w), fx.child_y(&w));
            fx.remove(&w);
            fx.put(&w, x, y);
        }
    }
}

// ---------------------------------------------------------------- tabs

fn new_tab_url(br: &Br) -> String {
    match s_str(&br.settings, "general.newTab").as_str() {
        "blank" => "about:blank".into(),
        "home" => s_str(&br.settings, "general.homepage"),
        _ => "my://start".into(),
    }
}

pub fn active_view(b: &B) -> Option<WebView> {
    let br = b.borrow();
    br.tabs.iter().find(|t| t.id == br.active).and_then(|t| t.view.clone())
}

pub fn with_tab<F: FnOnce(&mut Tab)>(b: &B, id: u32, f: F) {
    if let Some(t) = b.borrow_mut().tabs.iter_mut().find(|t| t.id == id) {
        f(t);
    }
}

/// The system Downloads folder. Windows: the real known folder (it can be moved to another drive or OneDrive,
/// so %USERPROFILE%\Downloads is not always it).
fn downloads_dir() -> String {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return s;
            }
        }
    }
    if cfg!(windows) {
        if let Ok(h) = std::env::var("USERPROFILE") {
            return format!("{h}\\Downloads");
        }
    }
    std::env::var("XDG_DOWNLOAD_DIR").unwrap_or_else(|_| format!("{}/Downloads", std::env::var("HOME").unwrap_or_else(|_| ".".into())))
}

/// Download settings as last seen: WebView2 can raise DownloadStarting while the browser state is borrowed,
/// and then the settings could not be read (downloads went to the system folder, no Save dialog).
static DL_PREFS: Mutex<Option<(bool, String)>> = Mutex::new(None);

pub fn note_dl_prefs(settings: &Value) {
    *DL_PREFS.lock().unwrap() = Some((s_bool(settings, "downloads.askWhere", false), save_dir(settings)));
}

/// (ask where to save, folder): from the live settings, else the last copy seen.
pub fn dl_prefs() -> (bool, String) {
    if let Some(p) = with_br(|br| (s_bool(&br.settings, "downloads.askWhere", false), save_dir(&br.settings))) {
        *DL_PREFS.lock().unwrap() = Some(p.clone());
        return p;
    }
    #[cfg(windows)]
    dl::log("download settings busy: using the last copy");
    DL_PREFS.lock().unwrap().clone().unwrap_or_else(|| (false, downloads_dir()))
}

/// Where downloads go: Settings > Downloads > Download folder, else the system Downloads folder.
pub fn save_dir(settings: &Value) -> String {
    let set = s_str(settings, "downloads.directory");
    let set = set.trim();
    if set.is_empty() { downloads_dir() } else { set.to_string() }
}

fn unique_path(dir: &str, name: &str) -> PathBuf {
    let name = if name.is_empty() { "download" } else { name };
    let mut path = PathBuf::from(dir).join(name);
    let mut n = 1;
    while path.exists() || dlown::part_path(&path).exists() {
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) => (s.to_string(), format!(".{e}")),
            None => (name.to_string(), String::new()),
        };
        path = PathBuf::from(dir).join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    path
}

/// A web view inside the window. `src` names it in messages ("tabs", "toolbar", "tab:5" ...).
fn make_view(b: &B, src: &str, url: &str, private: bool, chrome: bool, bounds: Rect, visible: bool) -> WebView {
    let ua = if chrome { None } else { more::identity_for(b, url).map(|id| more::ua_of(&id).to_string()) };
    let (proxy, root, filter) = {
        let br = b.borrow();
        (br.proxy.clone(), br.root.clone(), if chrome { None } else { extra::filter_script(b) })
    };
    let mut br = b.borrow_mut();
    let Br { ctx, pctx, win, .. } = &mut *br;
    let ctx = if private { pctx } else { ctx };
    make_view_raw(ctx, win, &proxy, &root, filter, src, url, private, chrome, bounds, visible, ua)
}

/// Every view must start the browser with the same options (WebView2 shares one browser per data folder):
/// the PAC script for home network mode.
#[cfg(windows)]
fn browser_args() -> String {
    let mut args = String::from("--disable-features=msWebOOUI,msPdfOOUI --autoplay-policy=no-user-gesture-required");
    if let Some(pac) = homenet::pac_script() {
        use base64::Engine as _;
        args.push_str(" --proxy-pac-url=data:application/x-ns-proxy-autoconfig;base64,");
        args.push_str(&base64::engine::general_purpose::STANDARD.encode(pac));
    }
    args
}

#[allow(clippy::too_many_arguments)]
fn make_view_raw(ctx: &mut WebContext, win: &Window, proxy: &EventLoopProxy<Ev>, root: &std::path::Path, filter: Option<String>, src: &str, url: &str, private: bool, chrome: bool, bounds: Rect, visible: bool, ua: Option<String>) -> WebView {
    let pre = std::fs::read_to_string(root.join(if chrome { "preload.js" } else { "page-preload.js" })).unwrap_or_default();
    let mut script = keys_script();
    script.push('\n');
    script.push_str(&shim(src, &pre, chrome));
    if let Some(f) = filter {
        script.push('\n');
        script.push_str(&f);
    }
    // live page translation (the script itself stays off our own pages)
    if !chrome {
        script.push('\n');
        script.push_str(translate::JS);
    }
    if debug() {
        let _ = std::fs::write(format!("/tmp/mbshim-{}.js", src.replace(':', "_")), &script);
    }
    let registered = ctx.is_custom_protocol_registered(SCHEME);
    let mut wb = WebViewBuilder::new_with_web_context(ctx);
    // a view made for a page's own new window (opened_window) must not navigate: WebView2 loads it itself
    #[cfg(windows)]
    let opener_env = OPENER_ENV.with(|e| e.borrow_mut().take());
    #[cfg(windows)]
    let for_opener = opener_env.is_some();
    #[cfg(not(windows))]
    let for_opener = false;
    if !for_opener {
        wb = wb.with_url(to_engine(url));
    }
    wb = wb
        .with_bounds(bounds)
        .with_visible(visible)
        .with_initialization_script_for_main_only(script, false)
        .with_devtools(true)
        .with_clipboard(true)
        .with_incognito(private)
        .with_hotkeys_zoom(false);
    if let Some(ua) = ua {
        wb = wb.with_user_agent(ua);
    }
    #[cfg(windows)]
    {
        use wry::WebViewBuilderExtWindows;
        wb = wb.with_additional_browser_args(browser_args());
        wb = wb.with_browser_accelerator_keys(false);
        // every view shares one WebView2 environment: without one, wry starts a new environment for each view
        // and the window waits for it (on top of the view itself) every time a tab opens
        if let Some(env) = opener_env.or_else(|| SHARED_ENV.with(|e| e.borrow().clone())) {
            wb = wb.with_environment(env);
        }
        if chrome {
            wb = wb.with_default_context_menus(false);
        }
    }
    if !registered {
        let p = Arc::new(Mutex::new(proxy.clone()));
        wb = wb.with_asynchronous_custom_protocol(SCHEME.into(), move |_id, req, resp| {
            let _ = p.lock().unwrap().send_event(Ev::Proto { uri: req.uri().to_string(), resp });
        });
    }
    if chrome {
        wb = wb.with_transparent(wins::split_src(src).0 == "overlay");
    }
    #[cfg(not(windows))]
    if !chrome {
        if let Some(port) = homenet::proxy_port() {
            wb = wb.with_proxy_config(wry::ProxyConfig::Http(wry::ProxyEndpoint { host: "127.0.0.1".into(), port: port.to_string() }));
        }
    }
    {
        let p = proxy.clone();
        let s = src.to_string();
        let link_tab = src.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok());
        wb = wb.with_ipc_handler(move |req| {
            // a link middle/Ctrl+clicked: noted right here, since WebView2's new-window request for it can come
            // before the event loop gets to our message
            if req.body().starts_with("{\"k\":\"lnk\"") {
                if let Some(id) = link_tab {
                    *LINK_CLICK.lock().unwrap() = Some((id, std::time::Instant::now(), req.body().contains("\"s\":1")));
                }
                return;
            }
            let _ = p.send_event(Ev::Ipc { src: s.clone(), uri: req.uri().to_string(), body: req.body().clone() });
        });
    }
    {
        let p = proxy.clone();
        let s = src.to_string();
        wb = wb.with_on_page_load_handler(move |ev, url| {
            let _ = p.send_event(Ev::Load { src: s.clone(), started: matches!(ev, PageLoadEvent::Started), url });
        });
    }
    if let Some(id) = src.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok()) {
        let p = proxy.clone();
        wb = wb.with_document_title_changed_handler(move |title| {
            let _ = p.send_event(Ev::Title { tab: id, title });
        });
        let p = proxy.clone();
        wb = wb.with_new_window_req_handler(move |url, _features| {
            // magnet:, mailto: ... in a new window: straight to the app, no empty tab
            if is_external(&url) {
                open_external(&url);
                return NewWindowResponse::Deny;
            }
            // Windows: give the page a real new tab, so downloads, POST forms and one-time links opened in a
            // new window keep their request (re-opening the address in a tab of our own lost it)
            #[cfg(windows)]
            if let Some(core) = opened_window(id, &url, _features.opener.environment.clone()) {
                return NewWindowResponse::Create { webview: core };
            }
            let _ = p.send_event(Ev::Open { url, opener: id });
            NewWindowResponse::Deny
        });
        // Windows: our own handler on WebView2 (dl.rs) reports progress and resumes interrupted downloads
        #[cfg(not(windows))]
        {
            let p = proxy.clone();
            wb = wb.with_download_started_handler(move |url, path| {
            let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| url.rsplit('/').next().unwrap_or("download").split('?').next().unwrap_or("download").to_string());
            let dir = dl_prefs().1;
            let _ = std::fs::create_dir_all(&dir);
            // the same downloader as on Windows (dlown.rs), so it can be tested here
            if url.starts_with("http://") || url.starts_with("https://") {
                let spec = dlown::Spec { url: url.clone(), cookie: String::new(), ua: String::new(), referer: String::new(), proxy: None };
                dlown::begin(spec, unique_path(&dir, &name), &p, false);
                return false;
            }
            *path = unique_path(&dir, &name);
            let _ = p.send_event(Ev::DlStart { url, path: path.clone() });
            true
        });
        let p = proxy.clone();
        wb = wb.with_download_completed_handler(move |url, path, ok| {
            let _ = p.send_event(Ev::DlDone { url, path, ok });
        });
        }
        wb = wb.with_navigation_handler(move |url| {
            // links to other programs (mailto:, magnet: ...) go to the system
            if !is_external(&url) {
                return true;
            }
            open_external(&url);
            false
        });
    }
    #[cfg(target_os = "linux")]
    let v = {
        // Linux is only a test target: wry's X11 child windows never get the keyboard, so the views go
        // into a GtkFixed inside the window instead (set_bounds positions them there)
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let fixed = wins::fixed_for(win);
        let v = wb.build_gtk(&fixed).expect("could not create a web view");
        let _ = v.set_bounds(bounds);
        v
    };
    #[cfg(not(target_os = "linux"))]
    let v = wb.build_as_child(win).expect("could not create a web view");
    #[cfg(windows)]
    if SHARED_ENV.with(|e| e.borrow().is_none()) {
        use wry::WebViewExtWindows;
        let env = v.environment();
        SHARED_ENV.with(|e| *e.borrow_mut() = Some(env));
    }
    if !chrome {
        dl::attach(&v, proxy);
    }
    Rc::new(v)
}

#[cfg(target_os = "linux")]
thread_local! {
    static FIXED: RefCell<std::collections::HashMap<tao::window::WindowId, gtk::Fixed>> = RefCell::new(Default::default());
}

pub fn debug() -> bool {
    std::env::var_os("MB_DEBUG").is_some()
}

/// Links to other programs (magnet:, mailto:, steam: ...), which go to the system instead of a web view.
fn is_external(url: &str) -> bool {
    let scheme = url.split(':').next().unwrap_or("").to_lowercase();
    !scheme.is_empty() && !matches!(scheme.as_str(), "http" | "https" | "about" | "data" | "blob" | "file" | "mbrowser" | "javascript" | "view-source")
}

fn open_external(target: &str) {
    #[cfg(windows)]
    {
        // the shell's own "open": the registered app for magnet:/mailto:, the program for an .exe, etc.
        use windows::core::PCWSTR;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
        let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
        let r = unsafe { ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(w.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
        // 32 or less is an error (no app for it, ...): fall back to the old way, which shows Windows' own "pick an app"
        if r.0 as isize <= 32 {
            let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", target]).spawn();
        }
    }
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(target).spawn();
}

#[cfg(windows)]
thread_local! {
    /// the opener's environment for the next view (a page's own new window)
    static OPENER_ENV: RefCell<Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment>> = const { RefCell::new(None) };
    /// the environment of the first view, used by every later one (same data folder and browser options)
    static SHARED_ENV: RefCell<Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment>> = const { RefCell::new(None) };
    static THE_BR: RefCell<std::rc::Weak<RefCell<Br>>> = RefCell::new(std::rc::Weak::new());
}

/// Read the browser state from places that have no handle on it (WebView2 callbacks); None while it is borrowed.
#[cfg(windows)]
pub fn with_br<R>(f: impl FnOnce(&Br) -> R) -> Option<R> {
    let b = THE_BR.with(|w| w.borrow().upgrade())?;
    let br = b.try_borrow().ok()?;
    Some(f(&br))
}

/// Linux test builds: no WebView2 callbacks, the settings copy from `note_dl_prefs` is enough
#[cfg(not(windows))]
pub fn with_br<R>(_f: impl FnOnce(&Br) -> R) -> Option<R> {
    None
}

/// The last link middle- or Ctrl+clicked on a web page: (tab, when, Shift held).
static LINK_CLICK: Mutex<Option<(u32, std::time::Instant, bool)>> = Mutex::new(None);

/// Whether a new window `opener` asks for now should be a background tab: a link middle/Ctrl+clicked a moment
/// ago follows tabs.middleClick (default background, Shift = the other way); other new windows (target=_blank,
/// window.open) keep tabs.newTabFocus.
fn new_window_background(settings: &Value, opener: u32) -> bool {
    let click = LINK_CLICK.lock().unwrap().take();
    if let Some((tab, at, shift)) = click {
        if tab == opener && at.elapsed() < std::time::Duration::from_millis(1500) {
            return (s_str(settings, "tabs.middleClick") != "foreground") != shift;
        }
    }
    s_str(settings, "tabs.newTabFocus") == "background"
}

/// A tab for a page's window.open / target=_blank, handed to WebView2 to load (None = do it the old way).
#[cfg(windows)]
fn opened_window(opener: u32, url: &str, env: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment) -> Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2> {
    use wry::WebViewExtWindows;
    let b = THE_BR.with(|w| w.borrow().upgrade())?;
    // never while something holds the browser state (the view is made while WebView2 pumps messages)
    if b.try_borrow_mut().is_err() {
        return None;
    }
    let (private, bg) = {
        let br = b.borrow();
        (br.tabs.iter().find(|t| t.id == opener).is_some_and(|t| t.private), new_window_background(&br.settings, opener))
    };
    OPENER_ENV.with(|e| *e.borrow_mut() = Some(env));
    let target = from_engine(url);
    // making the view pumps Windows messages, and this callback did not come through our event handler, so tao
    // would call it in the middle of new_tab: it waits (see NESTED) until this is done
    NESTED.with(|n| n.set(n.get() + 1));
    let v = new_tab(&b, Some(if target.is_empty() { "about:blank" } else { &target }), private, bg);
    NESTED.with(|n| n.set(n.get() - 1));
    OPENER_ENV.with(|e| e.borrow_mut().take());
    unsafe { v.controller().CoreWebView2().ok() }
}

pub fn new_tab(b: &B, url: Option<&str>, private: bool, background: bool) -> WebView {
    let (id, target) = {
        let mut br = b.borrow_mut();
        let id = br.next;
        br.next += 1;
        (id, url.map(|u| u.to_string()).unwrap_or_else(|| new_tab_url(&br)))
    };
    let pr = page_rect(b);
    let tab_ua = more::identity_for(b, &target);
    let view = make_view(b, &format!("tab:{id}"), &target, private, false, pr, false);
    let pos = {
        let br = b.borrow();
        let after = s_str(&br.settings, "tabs.newTabPosition") == "afterCurrent";
        if after { br.tabs.iter().position(|t| t.id == br.active).map(|p| p + 1).unwrap_or(br.tabs.len()) } else { br.tabs.len() }
    };
    b.borrow_mut().tabs.insert(pos, Tab {
        id, view: Some(view.clone()), title: String::new(), url: target, loading: true, pinned: false, private, muted: false, hover: String::new(),
        custom: None, group: None, readable: false, reader_on: false, zoom: 1.0, ua: tab_ua,
        hist: vec![], hidx: 0, vback: vec![], vfwd: vec![], vnav: false,
    });
    if !background {
        switch_tab(b, id);
    } else {
        idle::hidden(&view);
    }
    raise_overlay(b);
    lock::keep_on_top(b);
    push(b);
    view
}

/// A tab from the last session, at the end of the strip, without a view yet (made when it is first shown).
pub fn add_pending_tab(b: &B, url: &str, name: &str) -> u32 {
    let mut br = b.borrow_mut();
    let id = br.next;
    br.next += 1;
    br.tabs.push(Tab {
        id, view: None, title: name.to_string(), url: url.to_string(), loading: false, pinned: false, private: false, muted: false, hover: String::new(),
        custom: None, group: None, readable: false, reader_on: false, zoom: 1.0, ua: None,
        hist: vec![], hidx: 0, vback: vec![], vfwd: vec![], vnav: false,
    });
    id
}

/// Make the view of a restored tab that has none yet; it loads the tab's address.
fn ensure_view(b: &B, id: u32) {
    let Some(url) = b.borrow().tabs.iter().find(|t| t.id == id && t.view.is_none()).map(|t| t.url.clone()) else { return };
    let pr = page_rect(b);
    let ua = more::identity_for(b, &url);
    let view = make_view(b, &format!("tab:{id}"), &url, false, false, pr, false);
    with_tab(b, id, |t| {
        t.view = Some(view);
        t.ua = ua;
        t.loading = true;
    });
    raise_overlay(b);
    lock::keep_on_top(b);
}

/// Duplicate a tab with its back/forward history. WebView2 cannot copy a view's history, so the new tab
/// starts at the page and keeps the rest as `vback`/`vfwd`, which Back/Forward step through.
fn duplicate_tab(b: &B, id: u32) {
    let Some((url, private, back, fwd)) = b.borrow().tabs.iter().find(|t| t.id == id).map(|t| {
        let i = t.hidx.min(t.hist.len().saturating_sub(1));
        let mut back = t.vback.clone();
        let mut fwd = t.vfwd.clone();
        if !t.hist.is_empty() {
            back.extend(t.hist[..i].iter().cloned());
            fwd.extend(t.hist[i + 1..].iter().rev().cloned());
        }
        (t.url.clone(), t.private, back, fwd)
    }) else {
        return;
    };
    let nv = new_tab(b, Some(&url), private, false);
    let mut br = b.borrow_mut();
    if let Some(t) = br.tabs.iter_mut().find(|t| t.view.as_ref().is_some_and(|v| Rc::ptr_eq(v, &nv))) {
        t.vback = back;
        t.vfwd = fwd;
    }
}

/// Swap the page in place (no new history entry), for stepping through `vback`/`vfwd`.
fn replace_page(b: &B, id: u32, u: &str) {
    let v = b.borrow().tabs.iter().find(|t| t.id == id).and_then(|t| t.view.clone());
    if let Some(v) = v {
        with_tab(b, id, |t| t.vnav = true);
        v.run_js(&format!("location.replace({})", json!(to_engine(u))));
    }
}

fn nav_back(b: &B) {
    let id = b.borrow().active;
    let Some(v) = active_view(b) else { return };
    if v.can_go_back().unwrap_or(false) {
        let _ = v.go_back();
        return;
    }
    let mut target = None;
    with_tab(b, id, |t| {
        if let Some(u) = t.vback.pop() {
            t.vfwd.push(t.url.clone());
            target = Some(u);
        }
    });
    if let Some(u) = target {
        replace_page(b, id, &u);
    }
}

fn nav_forward(b: &B) {
    let id = b.borrow().active;
    let Some(v) = active_view(b) else { return };
    if v.can_go_forward().unwrap_or(false) {
        let _ = v.go_forward();
        return;
    }
    if v.can_go_back().unwrap_or(false) {
        return;
    }
    let mut target = None;
    with_tab(b, id, |t| {
        if let Some(u) = t.vfwd.pop() {
            t.vback.push(t.url.clone());
            target = Some(u);
        }
    });
    if let Some(u) = target {
        replace_page(b, id, &u);
    }
}

/// Give a tab a new web view at its current address (it picks up the current blocker script).
pub fn renew_view(b: &B, id: u32) {
    let Some((url, private, active)) = b.borrow().tabs.iter().find(|t| t.id == id && t.view.is_some()).map(|t| (t.url.clone(), t.private, t.id == b.borrow().active)) else {
        // (a restored tab that was never shown gets the current scripts when its view is made)
        return;
    };
    let pr = page_rect(b);
    let new_ua = more::identity_for(b, &url);
    let view = make_view(b, &format!("tab:{id}"), &url, private, false, pr, active);
    let old = {
        let mut br = b.borrow_mut();
        br.tabs.iter_mut().find(|t| t.id == id).map(|t| {
            t.loading = true;
            t.ua = new_ua.clone();
            std::mem::replace(&mut t.view, Some(view.clone()))
        })
    };
    if let Some(o) = old.flatten() {
        dl::park(o);
    }
    raise_overlay(b);
    lock::keep_on_top(b);
    if active {
        view.grab_focus();
    }
    push(b);
}

fn raise_overlay(b: &B) {
    let ov = b.borrow().overlay_v.clone();
    raise(&ov);
}

pub fn switch_tab(b: &B, id: u32) {
    if !b.borrow().tabs.iter().any(|t| t.id == id) {
        return;
    }
    ensure_view(b, id);
    let (old, new) = {
        let br = b.borrow();
        (br.tabs.iter().find(|t| t.id == br.active).and_then(|t| t.view.clone()), br.tabs.iter().find(|t| t.id == id).and_then(|t| t.view.clone()))
    };
    if let Some(n) = &new {
        idle::shown(n);
        let _ = n.set_bounds(page_rect(b));
        let _ = n.set_visible(true);
    }
    if let Some(o) = old {
        if new.as_ref().is_none_or(|n| !Rc::ptr_eq(n, &o)) {
            let _ = o.set_visible(false);
            idle::hidden(&o);
        }
    }
    b.borrow_mut().active = id;
    hide_overlay(b, false);
    if let Some(n) = new {
        if !lock::is_locked() {
            n.grab_focus();
        }
    }
    push(b);
}

pub fn close_tab(b: &B, id: u32) {
    // the last tab leaves a fresh speed dial instead of closing the window (tabs.lastTabSpeedDial)
    // (only in the last window: another window just closes with its last tab)
    let last = b.borrow().tabs.len() == 1 && b.borrow().tabs[0].id == id && b.borrow().others.is_empty();
    if last && s_bool(&b.borrow().settings, "tabs.lastTabSpeedDial", true) {
        new_tab(b, Some("my://start"), false, false);
    }
    let (next, empty, gone) = {
        let mut br = b.borrow_mut();
        let Some(pos) = br.tabs.iter().position(|t| t.id == id) else { return };
        let t = br.tabs.remove(pos);
        if is_web(&t.url) && !t.private {
            br.closed.push(t.url.clone());
        }
        // tabs.afterClose: the tab on the left (default), or on the right
        let left = s_str(&br.settings, "tabs.afterClose") != "right" && s_str(&br.settings, "tabs.afterClose") != "opener";
        let n = br.tabs.len();
        let next = if br.active == id && n > 0 { br.tabs.get(if left && pos > 0 { pos - 1 } else { pos.min(n - 1) }).map(|t| t.id) } else { None };
        (next, br.tabs.is_empty(), t.view)
    };
    if let Some(gone) = gone {
        dl::park(gone);
    }
    if empty {
        let w = b.borrow().wid;
        wins::close_window(b, w);
        return;
    }
    if let Some(n) = next {
        switch_tab(b, n);
    }
    push(b);
    schedule_save(b);
}

pub fn go_text(b: &B, text: &str) {
    go(b, text)
}

fn go(b: &B, text: &str) {
    let temp = b.borrow_mut().x.engine_temp.take();
    let url = match temp {
        Some(e) => {
            let mut s = b.borrow().settings.clone();
            s["search"]["default"] = json!(e);
            normalize(&s, text)
        }
        None => normalize(&b.borrow().settings, text),
    };
    push(b);
    if let Some(v) = active_view(b) {
        v.load_uri(&url);
        v.grab_focus();
    }
}

fn reopen_closed(b: &B) {
    let u = b.borrow_mut().closed.pop();
    if let Some(u) = u {
        new_tab(b, Some(&u), false, false);
    }
}

fn cycle(b: &B, dir: i32) {
    let target = {
        let br = b.borrow();
        let n = br.tabs.len() as i32;
        if n < 2 {
            return;
        }
        let i = br.tabs.iter().position(|t| t.id == br.active).unwrap_or(0) as i32;
        br.tabs[((i + dir + n) % n) as usize].id
    };
    switch_tab(b, target);
}

fn set_zoom(b: &B, z: f64) {
    let v = {
        let mut br = b.borrow_mut();
        let a = br.active;
        br.tabs.iter_mut().find(|t| t.id == a).map(|t| {
            t.zoom = z.clamp(0.3, 3.0);
            (t.view.clone(), t.zoom)
        })
    };
    if let Some((Some(v), z)) = v {
        let _ = v.zoom(z);
    }
    push(b);
}

fn zoom(b: &B, dir: i32) {
    let cur = b.borrow().tabs.iter().find(|t| t.id == b.borrow().active).map_or(1.0, |t| t.zoom);
    set_zoom(b, if dir == 0 { 1.0 } else { cur + 0.1 * dir as f64 });
}

fn reload(b: &B) {
    if let Some(v) = active_view(b) {
        let _ = v.reload();
    }
}

fn focus_url(b: &B) {
    let t = b.borrow().tool_v.clone();
    t.grab_focus();
    emit(&t, "focus-url", json!([]));
}

// ---------------------------------------------------------------- overlay

fn show_overlay(b: &B, mode: &str, data: Value, r: (f64, f64, f64, f64)) {
    let ov = {
        let mut br = b.borrow_mut();
        br.mode = Some(mode.to_string());
        br.overlay_rect = r;
        br.overlay_v.clone()
    };
    let _ = ov.set_bounds(rect(r.0, r.1, r.2, r.3));
    let _ = ov.set_visible(true);
    raise(&ov);
    emit(&ov, "overlay:open", json!([mode, data]));
    // lists under a page's login / card / address field must leave the keyboard with that field
    let under_field = matches!(mode, "card" | "addr") || (mode == "pw" && b.borrow().x.pw_view == "fill");
    if mode != "suggest" && mode != "fx" && !under_field {
        ov.grab_focus();
    }
}

fn set_overlay_size(b: &B, w: f64, h: f64) {
    let (ov, r) = {
        let mut br = b.borrow_mut();
        br.overlay_rect.2 = w;
        br.overlay_rect.3 = h;
        (br.overlay_v.clone(), br.overlay_rect)
    };
    let _ = ov.set_bounds(rect(r.0, r.1, r.2, r.3));
}

pub fn hide_overlay(b: &B, refocus: bool) {
    let (ov, had, mode) = {
        let mut br = b.borrow_mut();
        let m = br.mode.take();
        (br.overlay_v.clone(), m.is_some(), m)
    };
    if !had {
        return;
    }
    let _ = ov.set_visible(false);
    if matches!(mode.as_deref(), Some("menu") | Some("dlpanel")) {
        more::menu_closed();
    }
    if mode.as_deref() == Some("find") {
        if let Some(v) = active_view(b) {
            v.run_js("try{window.getSelection().removeAllRanges()}catch(e){}");
        }
    }
    if refocus {
        if let Some(v) = active_view(b) {
            v.grab_focus();
        }
    }
}

fn open_find(b: &B) {
    let (w, _) = size(b);
    show_overlay(b, "find", json!({}), (w - 400.0, TAB_H + TOOL_H + 6.0, 390.0, 48.0));
}

fn open_palette(b: &B) {
    let (w, h) = size(b);
    let ww = 680f64.min(w - 40.0);
    show_overlay(b, "palette", json!({}), ((w - ww) / 2.0, 60.0, ww, 470f64.min((h - 90.0).max(120.0))));
}

fn open_bookmark_popup(b: &B) {
    let (url, title, saved, folder, folders) = {
        let br = b.borrow();
        let Some(t) = br.tabs.iter().find(|t| t.id == br.active) else { return };
        if !is_web(&t.url) {
            return;
        }
        let ex = br.bookmarks.iter().find(|x| x["url"].as_str() == Some(&t.url) && !x["deleted"].as_bool().unwrap_or(false));
        let mut folders: Vec<String> = br.bookmarks.iter().filter_map(|x| x["folder"].as_str().filter(|s| !s.is_empty()).map(|s| s.to_string())).collect();
        folders.sort();
        folders.dedup();
        (t.url.clone(), t.title.clone(), ex.is_some(), ex.and_then(|x| x["folder"].as_str()).unwrap_or("").to_string(), folders)
    };
    if b.borrow().mode.as_deref() == Some("bookmark") {
        hide_overlay(b, true);
        return;
    }
    let (w, _) = size(b);
    show_overlay(b, "bookmark", json!({"url": url, "title": title, "bookmarked": saved, "folder": folder, "folders": folders, "inSpeedDial": false}), (w - 332.0, TAB_H + TOOL_H, 320.0, 300.0));
}

// ---------------------------------------------------------------- suggestions and the palette

pub fn matches(terms: &[String], fields: &[&str]) -> bool {
    let s = fields.join(" ").to_lowercase();
    terms.iter().all(|t| s.contains(t))
}

fn suggest_items(br: &Br, text: &str) -> Vec<Value> {
    let q = text.trim();
    if q.is_empty() {
        return vec![];
    }
    let terms: Vec<String> = q.to_lowercase().split_whitespace().map(|s| s.to_string()).collect();
    let mut out: Vec<Value> = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut add = |it: Value, key: String, out: &mut Vec<Value>| {
        if seen.insert(key) {
            out.push(it);
        }
    };
    let urlish = is_scheme_url(q) || looks_like_domain(q) || host_port(q) || q.to_lowercase().starts_with("localhost");
    let eng = q.split_once(' ').map(|(f, r)| (engine(&br.settings, Some(f)), f.to_string(), r.to_string())).filter(|(e, f, _)| e["nick"].as_str() == Some(f.as_str()));
    if urlish {
        add(json!({"kind":"search","text":q,"label":normalize(&br.settings, q),"detail":"Go to address","icon":"→"}), format!("q:{q}"), &mut out);
    } else if let Some((e, _, r)) = eng {
        add(json!({"kind":"search","text":q,"label":format!("Search {} for “{}”", e["name"].as_str().unwrap_or(""), r),"detail":e["name"],"icon":"🔍"}), format!("q:{q}"), &mut out);
    } else {
        let e = engine(&br.settings, None);
        add(json!({"kind":"search","text":q,"label":format!("Search for “{q}”"),"detail":e["name"],"icon":"🔍"}), format!("q:{q}"), &mut out);
    }
    for t in br.tabs.iter().filter(|t| t.id != br.active && matches(&terms, &[&t.title, &t.url])).take(3) {
        add(json!({"kind":"tab","id":t.id,"url":t.url,"label":if t.title.is_empty(){&t.url}else{&t.title},"detail":"Switch to tab","icon":"▭"}), t.url.clone(), &mut out);
    }
    for b in br.bookmarks.iter().filter(|b| !b["deleted"].as_bool().unwrap_or(false) && matches(&terms, &[b["title"].as_str().unwrap_or(""), b["url"].as_str().unwrap_or("")])).take(4) {
        let u = b["url"].as_str().unwrap_or("").to_string();
        let t = b["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(&u).to_string();
        add(json!({"kind":"url","url":u,"label":t,"detail":u,"icon":"★"}), u.clone(), &mut out);
    }
    let now = now_ms() as f64;
    let mut agg: std::collections::HashMap<String, (f64, String)> = std::collections::HashMap::new();
    for h in &br.history {
        if h["deleted"].as_bool().unwrap_or(false) {
            continue;
        }
        let (u, t) = (h["url"].as_str().unwrap_or(""), h["title"].as_str().unwrap_or(""));
        if !matches(&terms, &[t, u]) {
            continue;
        }
        let age = now - h["time"].as_f64().unwrap_or(0.0);
        let e = agg.entry(u.to_string()).or_insert((0.0, t.to_string()));
        e.0 += (-age / (14.0 * 864e5)).exp() + 0.2;
        if !t.is_empty() {
            e.1 = t.to_string();
        }
    }
    let mut h: Vec<(String, (f64, String))> = agg.into_iter().collect();
    h.sort_by(|a, b| b.1 .0.partial_cmp(&a.1 .0).unwrap_or(std::cmp::Ordering::Equal));
    for (u, (_, t)) in h.into_iter().take(5) {
        add(json!({"kind":"url","url":u,"label":if t.is_empty(){u.clone()}else{t},"detail":u,"icon":"🕘","forgettable":true}), u.clone(), &mut out);
    }
    out.truncate(10);
    out
}

fn palette_items(br: &Br, q: &str) -> Vec<Value> {
    let terms: Vec<String> = q.to_lowercase().split_whitespace().map(|s| s.to_string()).collect();
    let mut out = vec![];
    for t in br.tabs.iter().filter(|t| matches(&terms, &[&t.title, &t.url])).take(8) {
        out.push(json!({"kind":"tab","id":t.id,"label":if t.title.is_empty(){&t.url}else{&t.title},"detail":format!("Open tab · {}", t.url)}));
    }
    for b in br.bookmarks.iter().filter(|b| !b["deleted"].as_bool().unwrap_or(false) && matches(&terms, &[b["title"].as_str().unwrap_or(""), b["url"].as_str().unwrap_or("")])).take(8) {
        out.push(json!({"kind":"url","url":b["url"],"label":b["title"],"detail":b["url"]}));
    }
    out
}

fn run_item(b: &B, item: &Value) {
    hide_overlay(b, false);
    match item["kind"].as_str() {
        Some("tab") => {
            if let Some(id) = item["id"].as_u64() {
                switch_tab(b, id as u32);
            }
        }
        Some("url") => {
            if let (Some(u), Some(v)) = (item["url"].as_str(), active_view(b)) {
                v.load_uri(u);
                v.grab_focus();
            }
        }
        Some("search") => go(b, item["text"].as_str().unwrap_or("")),
        _ => {}
    }
}

fn show_suggestions(b: &B) {
    let (ov, items, sel) = {
        let br = b.borrow();
        (br.overlay_v.clone(), br.suggest.clone(), br.sel)
    };
    let w = size(b).0;
    set_overlay_size(b, 760f64.min((w - 190.0).max(200.0)), items.len() as f64 * 36.0 + 12.0);
    emit(&ov, "suggest:items", json!([items, sel]));
}

// ---------------------------------------------------------------- menus (native, through muda)

fn popup(b: &B, items: &[(&str, String)]) {
    let m: Vec<more::Mi> = items
        .iter()
        .map(|(label, id)| if label.is_empty() { more::Mi::Sep } else { more::Mi::Item(label.to_string(), id.clone(), None, true) })
        .collect();
    more::popup_themed(b, &m, None);
}

fn main_menu(b: &B) {
    if more::menu_just_closed() {
        return;
    }
    more::main_menu(b);
}

/// The profile button: sync status, every profile (click opens it), manage, sync settings, quit.
fn profile_menu(b: &B) {
    let (signed, status) = {
        let br = b.borrow();
        let st = &br.settings;
        (!s_str(st, "sync.token").is_empty() && !s_str(st, "sync.server").is_empty(), br.x.sync_status.clone())
    };
    let ok = signed && status.starts_with("Last synced");
    let sync_label = if !signed {
        "\u{26aa}  Sync not signed in".to_string()
    } else if ok {
        format!("\u{1f7e2}  {status}")
    } else {
        format!("\u{1f534}  Sync: {}", if status.is_empty() { "waiting" } else { &status })
    };
    let me = extra::profile_id();
    let reg = extra::load_profiles();
    let list: Vec<Value> = reg["profiles"].as_array().map(|a| a.iter().map(lock::public).collect()).unwrap_or_default();
    let labels: Vec<(String, String)> = list
        .iter()
        .map(|p| {
            let id = p["id"].as_str().unwrap_or("default");
            let mark = if id == me { "\u{25cf}  " } else { "      " };
            let pw = if p["locked"].as_bool().unwrap_or(false) { "   (password)" } else { "" };
            (format!("{mark}{}{pw}", p["name"].as_str().unwrap_or("Profile")), if id == me { "-none".to_string() } else { format!("profile:{id}") })
        })
        .collect();
    let mut items: Vec<(&str, String)> = vec![(sync_label.as_str(), if signed { "sync:now".to_string() } else { "wizard".to_string() }), ("", "-".into())];
    for (l, id) in &labels {
        items.push((l.as_str(), id.clone()));
    }
    items.extend([
        ("", "-".to_string()),
        ("Add a profile…", "open:my://addprofile".to_string()),
        ("Manage profiles…", "open:my://settings#profiles".to_string()),
        ("Settings \u{2192} Sync", "open:my://settings#sync".to_string()),
        ("", "-".to_string()),
        ("Quit this profile", "quit".to_string()),
    ]);
    popup(b, &items);
}

fn tab_menu(b: &B, id: u32) {
    let (pinned, muted, grouped) = b.borrow().tabs.iter().find(|t| t.id == id).map_or((false, false, false), |t| (t.pinned, t.muted, t.group.is_some()));
    let f = |x: &str| format!("tab:{id}:{x}");
    let mut items = vec![
        ("New tab", "newtab".to_string()),
        ("Reload", f("reload")),
        ("Duplicate", f("dup")),
        (if pinned { "Unpin tab" } else { "Pin tab" }, f("pin")),
        (if muted { "Unmute tab" } else { "Mute tab" }, f("mute")),
        ("Move to new window", f("tonew")),
    ];
    if grouped {
        items.push(("Unstack tabs", f("unstack")));
    }
    items.extend([("", "-".to_string()), ("Reopen closed tab", "reopen".to_string()), ("Close other tabs", f("others")), ("Close tab", f("close"))]);
    popup(b, &items);
}

fn menu_cmd(b: &B, id: &str) {
    if more::menu_cmd(b, id) {
        return;
    }
    if let Some(u) = id.strip_prefix("open:") {
        new_tab(b, Some(u), false, false);
        return;
    }
    if let Some(rest) = id.strip_prefix("tab:") {
        let (n, what) = rest.split_once(':').unwrap_or(("", ""));
        let Ok(n) = n.parse::<u32>() else { return };
        let view = b.borrow().tabs.iter().find(|t| t.id == n).map(|t| (t.view.clone(), t.url.clone()));
        match what {
            "reload" => {
                if let Some((Some(v), _)) = view {
                    let _ = v.reload();
                }
            }
            "tonew" => {
                if b.borrow().tabs.len() > 1 {
                    wins::request(wins::NewWin { tab: Some(n), at: None, urls: vec![], private: false });
                }
            }
            "dup" => duplicate_tab(b, n),
            "pin" => {
                with_tab(b, n, |t| t.pinned = !t.pinned);
                push(b);
            }
            "mute" => mute_tab(b, n),
            "unstack" => {
                let g = b.borrow().tabs.iter().find(|t| t.id == n).and_then(|t| t.group.clone());
                for t in b.borrow_mut().tabs.iter_mut().filter(|t| t.group.is_some() && t.group == g) {
                    t.group = None;
                }
                push(b);
            }
            "others" => {
                let ids: Vec<u32> = b.borrow().tabs.iter().filter(|t| t.id != n && !t.pinned).map(|t| t.id).collect();
                for i in ids {
                    close_tab(b, i);
                }
            }
            "close" => close_tab(b, n),
            _ => {}
        }
        return;
    }
    match id {
        "newtab" => {
            new_tab(b, None, false, false);
        }
        "newwindow" => wins::request(wins::NewWin { tab: None, at: None, urls: vec![], private: false }),
        "privatetab" => {
            new_tab(b, None, true, false);
        }
        "privatewindow" => wins::request(wins::NewWin { tab: None, at: None, urls: vec![], private: true }),
        "reopen" => reopen_closed(b),
        "find" => open_find(b),
        "zoom:1" => zoom(b, 1),
        "zoom:-1" => zoom(b, -1),
        "zoom:0" => zoom(b, 0),
        "print" => {
            if let Some(v) = active_view(b) {
                let _ = v.print();
            }
        }
        "devtools" => {
            if let Some(v) = active_view(b) {
                v.open_devtools();
            }
        }
        "quit" => {
            save_all(&b.borrow());
            quit();
        }
        "lock" => lock::lock_now(b),
        "sync:now" => sync::start(b, None),
        "wizard" => wizard::open(b),
        _ => {
            if let Some(p) = id.strip_prefix("profile:") {
                let _ = extra::invoke(b, "profiles:open", &[json!(p)]);
            }
        }
    }
}

fn mute_tab(b: &B, id: u32) {
    let v = {
        let mut br = b.borrow_mut();
        br.tabs.iter_mut().find(|t| t.id == id).map(|t| {
            t.muted = !t.muted;
            (t.view.clone(), t.muted)
        })
    };
    if let Some((Some(v), m)) = v {
        v.run_js(&format!("document.querySelectorAll('video,audio').forEach(function(x){{x.muted={m}}})"));
    }
    push(b);
}

// ---------------------------------------------------------------- keyboard

fn key(b: &B, k: &str) {
    if lock::is_locked() {
        return;
    }
    match k {
        "cs:l" => lock::lock_now(b),
        "Escape" => {
            if b.borrow().mode.is_some() {
                hide_overlay(b, true);
            }
        }
        "a:ArrowLeft" => nav_back(b),
        "a:ArrowRight" => nav_forward(b),
        "a:Home" => {
            let h = s_str(&b.borrow().settings, "general.homepage");
            go(b, &h);
        }
        "F5" | "c:r" | "c:F5" => reload(b),
        "F6" | "c:l" => focus_url(b),
        "F12" => {
            if let Some(v) = active_view(b) {
                v.open_devtools();
            }
        }
        "F11" => {
            let full = b.borrow().win.fullscreen().is_some();
            b.borrow().win.set_fullscreen(if full { None } else { Some(tao::window::Fullscreen::Borderless(None)) });
        }
        "c:t" => {
            new_tab(b, None, false, false);
            focus_url(b);
        }
        "cs:t" => reopen_closed(b),
        "c:n" => wins::request(wins::NewWin { tab: None, at: None, urls: vec![], private: false }),
        "cs:n" => wins::request(wins::NewWin { tab: None, at: None, urls: vec![], private: true }),
        "cs:p" => {
            new_tab(b, None, true, false);
        }
        "c:w" => {
            let id = b.borrow().active;
            close_tab(b, id);
        }
        "c:f" => open_find(b),
        "c:d" => open_bookmark_popup(b),
        "cs:a" => open_palette(b),
        "c:u" => {
            let u = b.borrow().tabs.iter().find(|t| t.id == b.borrow().active).map(|t| t.url.clone()).unwrap_or_default();
            if is_web(&u) {
                new_tab(b, Some(&format!("view-source:{u}")), false, false);
            }
        }
        "c:," => {
            new_tab(b, Some("my://settings"), false, false);
        }
        "c:h" => {
            new_tab(b, Some("my://history"), false, false);
        }
        "c:j" => {
            new_tab(b, Some("my://downloads"), false, false);
        }
        "cs:o" | "cs:b" => {
            new_tab(b, Some("my://bookmarks"), false, false);
        }
        "c:p" => {
            if let Some(v) = active_view(b) {
                let _ = v.print();
            }
        }
        "c:+" | "c:=" => zoom(b, 1),
        "c:-" => zoom(b, -1),
        "c:0" => zoom(b, 0),
        "c:Tab" | "c:PageDown" => cycle(b, 1),
        "cs:Tab" | "c:PageUp" => cycle(b, -1),
        _ => {}
    }
}

// ---------------------------------------------------------------- IPC from the pages

pub fn arg_str(a: &[Value], i: usize) -> String {
    a.get(i).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

pub fn view_for(b: &B, src: &str) -> Option<WebView> {
    if src.contains('@') || src.starts_with("tab:") {
        return wins::view_any(b, src);
    }
    let br = b.borrow();
    match src {
        "tabs" => Some(br.tabs_v.clone()),
        "toolbar" => Some(br.tool_v.clone()),
        "status" => Some(br.status_v.clone()),
        "overlay" => Some(br.overlay_v.clone()),
        "lock" => br.lock_v.clone(),
        s => s.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok()).and_then(|id| br.tabs.iter().find(|t| t.id == id).and_then(|t| t.view.clone())),
    }
}

fn ipc(b: &B, src: &str, uri: &str, text: &str) {
    let Ok(mut m) = serde_json::from_str::<Value>(text) else { return };
    let tab = src.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok());
    match m["k"].as_str() {
        Some("key") => return key(b, m["key"].as_str().unwrap_or("")),
        Some("err") => {
            if debug() {
                eprintln!("js error in {src}: {}", m["m"].as_str().unwrap_or(""));
            }
            return;
        }
        Some("hover") => {
            if let Some(id) = tab {
                let u = m["u"].as_str().unwrap_or("").to_string();
                with_tab(b, id, |t| t.hover = u);
                push(b);
            }
            return;
        }
        _ => {}
    }
    from_engine_deep(&mut m);
    let ch = m["ch"].as_str().unwrap_or("").to_string();
    // a web page may only report its reader-view / find results; everything else needs one of our pages
    if let Some(id) = tab {
        if !from_engine(uri).starts_with("my://") {
            // a web page may only report its reader-view / find results and its login forms
            if m["k"] == "s" && matches!(ch.as_str(), "pw:captured" | "pw:form" | "pw:focus" | "pw:blur" | "card:focus" | "addr:focus") {
                let args: Vec<Value> = m["a"].as_array().cloned().unwrap_or_default();
                pw::page_send(b, id, &from_engine(uri), &ch, &args);
                return;
            }
            if m["k"] == "s" && ch == "tr:msg" {
                translate::message(b, id, &m["a"][0]);
                return;
            }
            if !matches!(ch.as_str(), "reader:found" | "reader:toggled" | "find:count" | "zoom:ctrl-wheel") {
                return;
            }
        }
    }
    let args: Vec<Value> = m["a"].as_array().cloned().unwrap_or_default();
    if m["k"] == "i" {
        let id = m["id"].as_u64().unwrap_or(0);
        if sync::async_invoke(b, &ch, &args, src, id)
            || vault::async_invoke(b, &ch, &args, src, id)
            || homenet::async_invoke(b, &ch, &args, src, id)
            || addprofile::async_invoke(b, &ch, &args, src, id)
            || lock::async_invoke(b, &ch, &args, src, id)
            || wizard::async_invoke(b, &ch, &args, src, id)
            || wallpaper::async_invoke(b, &ch, &args, src, id)
        {
            return;
        }
        if ch == "app:update-info" {
            update::update_info(b, src, id);
            return;
        }
        let r = invoke(b, &ch, &args);
        if let Some(v) = view_for(b, src) {
            v.run_js(&format!("window.__res({id},{});", r));
        }
    } else if !extra::send(b, &ch, &args, src) && !more::send(b, &ch, &args) {
        send(b, &ch, &args);
    }
}

fn send(b: &B, ch: &str, a: &[Value]) {
    match ch {
        "logins:show" => {
            if b.borrow().mode.as_deref() == Some("pw") {
                hide_overlay(b, true);
            } else {
                pw::key_clicked(b);
            }
        }
        "home:toggle" => homenet::toggle(b),
        "tab:new" => {
            let u = arg_str(a, 0);
            new_tab(b, if u.is_empty() { None } else { Some(&u) }, false, false);
            if u.is_empty() {
                focus_url(b);
            }
        }
        "tab:new-private" => {
            new_tab(b, None, true, false);
        }
        "tab:switch" => {
            if let Some(id) = a.first().and_then(|v| v.as_u64()) {
                switch_tab(b, id as u32);
            }
        }
        "tab:close" => {
            if let Some(id) = a.first().and_then(|v| v.as_u64()) {
                close_tab(b, id as u32);
            }
        }
        "tab:next" => cycle(b, 1),
        "tab:prev" => cycle(b, -1),
        "tab:mute" => {
            if let Some(id) = a.first().and_then(|v| v.as_u64()) {
                mute_tab(b, id as u32);
            }
        }
        "tab:menu" => {
            if let Some(id) = a.first().and_then(|v| v.as_u64()) {
                tab_menu(b, id as u32);
            }
        }
        "tab:strip-menu" => popup(b, &[("New tab", "newtab".into()), ("Reopen closed tab", "reopen".into())]),
        "tab:tearoff" => {
            // a tab dragged off the strip: onto another window's strip = move it there, else a new window
            if let Some(id) = a.first().and_then(|v| v.as_u64()).map(|v| v as u32) {
                let sf = b.borrow().win.scale_factor();
                let x = a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) * sf;
                let y = a.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0) * sf;
                if let Some(w) = wins::strip_at(b, x, y) {
                    wins::move_tab(b, id, w);
                } else if b.borrow().tabs.len() > 1 {
                    wins::request(wins::NewWin { tab: Some(id), at: Some((x, y)), urls: vec![], private: false });
                }
            }
        }
        "tab:move" => {
            if let Some(id) = a.first().and_then(|v| v.as_u64()) {
                let before = a.get(1).and_then(|v| v.as_u64());
                let mut br = b.borrow_mut();
                if let Some(pos) = br.tabs.iter().position(|t| t.id as u64 == id) {
                    let t = br.tabs.remove(pos);
                    let to = before.and_then(|bid| br.tabs.iter().position(|x| x.id as u64 == bid)).unwrap_or(br.tabs.len());
                    br.tabs.insert(to, t);
                }
                drop(br);
                push(b);
            }
        }
        "tab:active-click" => {
            if let Some(v) = active_view(b) {
                v.run_js("window.scrollTo({top:0,behavior:'smooth'})");
            }
        }
        "nav:go" => go(b, &arg_str(a, 0)),
        "nav:back" => nav_back(b),
        "nav:forward" => nav_forward(b),
        "nav:reload" => {
            let loading = b.borrow().tabs.iter().find(|t| t.id == b.borrow().active).is_some_and(|t| t.loading);
            if let Some(v) = active_view(b) {
                if loading {
                    v.run_js("window.stop()");
                } else {
                    let _ = v.reload();
                }
            }
        }
        "nav:stop" => {
            if let Some(v) = active_view(b) {
                v.run_js("window.stop()");
            }
        }
        "url:enter" => {
            let (item, text) = {
                let br = b.borrow();
                (if br.sel >= 0 { br.suggest.get(br.sel as usize).cloned() } else { None }, arg_str(a, 0))
            };
            hide_overlay(b, false);
            {
                let mut br = b.borrow_mut();
                br.suggest.clear();
                br.sel = -1;
            }
            match item {
                Some(it) => run_item(b, &it),
                None => go(b, &text),
            }
        }
        "suggest:query" => {
            let text = arg_str(a, 0);
            if matches!(b.borrow().mode.as_deref(), Some(m) if m != "suggest") {
                return;
            }
            let items = suggest_items(&b.borrow(), &text);
            if items.is_empty() {
                b.borrow_mut().suggest.clear();
                if b.borrow().mode.as_deref() == Some("suggest") {
                    hide_overlay(b, false);
                }
                return;
            }
            let was = b.borrow().mode.as_deref() == Some("suggest");
            {
                let mut br = b.borrow_mut();
                br.suggest = items.clone();
                br.sel = -1;
                br.typed = text;
            }
            if !was {
                let w = size(b).0;
                show_overlay(b, "suggest", json!({}), (150.0, TAB_H + TOOL_H - 2.0, 760f64.min((w - 190.0).max(200.0)), items.len() as f64 * 36.0 + 12.0));
            }
            show_suggestions(b);
        }
        "suggest:nav" => {
            let dir = a.first().and_then(|v| v.as_i64()).unwrap_or(1);
            let (fill, tool) = {
                let mut br = b.borrow_mut();
                if br.mode.as_deref() != Some("suggest") || br.suggest.is_empty() {
                    return;
                }
                let n = br.suggest.len() as i64;
                let mut sel = br.sel + if dir > 0 { 1 } else { -1 };
                if sel >= n {
                    sel = -1;
                }
                if sel < -1 {
                    sel = n - 1;
                }
                br.sel = sel;
                let fill = if sel >= 0 {
                    let it = &br.suggest[sel as usize];
                    if it["kind"] == "search" { it["text"].clone() } else { it["url"].clone() }
                } else {
                    json!(br.typed)
                };
                (fill, br.tool_v.clone())
            };
            show_suggestions(b);
            emit(&tool, "url:fill", json!([fill]));
        }
        "suggest:forget" => {
            let u = arg_str(a, 0);
            b.borrow_mut().history.retain(|h| h["url"].as_str() != Some(&u));
            let typed = b.borrow().typed.clone();
            let items = suggest_items(&b.borrow(), &typed);
            if items.is_empty() {
                hide_overlay(b, false);
            } else {
                {
                    let mut br = b.borrow_mut();
                    br.suggest = items;
                    br.sel = -1;
                }
                show_suggestions(b);
            }
            schedule_save(b);
        }
        "suggest:close" => {
            let b = b.clone();
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                if b.borrow().mode.as_deref() == Some("suggest") {
                    hide_overlay(&b, false);
                }
            });
        }
        "overlay:close" => hide_overlay(b, true),
        "overlay:resize" => {
            let h = a.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
            let mode = b.borrow().mode.clone();
            if h > 0.0 && mode.as_deref() == Some("bookmark") {
                set_overlay_size(b, 320.0, h.clamp(150.0, 520.0));
            }
            if h > 0.0 && mode.as_deref() == Some("dlpanel") {
                set_overlay_size(b, 380.0, h.max(120.0));
            }
            if h > 0.0 && mode.as_deref() == Some("menu") {
                let w = a.get(1).and_then(|v| v.as_f64()).unwrap_or(300.0);
                set_overlay_size(b, w.clamp(120.0, 900.0), h);
            }
        }
        "palette:run" => {
            if let Some(it) = a.first() {
                run_item(b, &it.clone());
            }
        }
        "menu:main" => main_menu(b),
        "bookmark:toggle" => open_bookmark_popup(b),
        "find:do" => {
            let text = arg_str(a, 0);
            let forward = a.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            if let Some(v) = active_view(b) {
                if text.is_empty() {
                    v.run_js("try{window.getSelection().removeAllRanges()}catch(e){}");
                } else {
                    let q = json!(text);
                    v.run_js(&format!(
                        "(function(){{var q={q};var t=(document.body&&document.body.innerText||'').toLowerCase(),s=q.toLowerCase(),n=0,i=0;while(s&&(i=t.indexOf(s,i))>=0){{n++;i+=s.length}}\
window.find(q,false,{back},true,false,false,false);window.ipc.postMessage(JSON.stringify({{k:'s',ch:'find:count',a:[n]}}))}})()",
                        back = !forward
                    ));
                }
            }
        }
        "find:count" => {
            let n = a.first().and_then(|v| v.as_u64()).unwrap_or(0);
            let ov = b.borrow().overlay_v.clone();
            emit(&ov, "find:result", json!([{"matches": n, "activeMatchOrdinal": 0, "finalUpdate": true}]));
        }
        "zoom:reset" => zoom(b, 0),
        "zoom:set" => {
            if let Some(p) = a.first().and_then(|v| v.as_f64()) {
                set_zoom(b, p / 100.0);
            }
        }
        "win:min" => b.borrow().win.set_minimized(true),
        "clip:set" => more::set_clipboard(&arg_str(a, 0)),
        "win:drag" => {
            let _ = b.borrow().win.drag_window();
        }
        "lock:now" => lock::lock_now(b),
        "profile:menu" => profile_menu(b),
        "win:max" => {
            let m = b.borrow().win.is_maximized();
            b.borrow().win.set_maximized(!m);
        }
        "win:close" => {
            let w = b.borrow().wid;
            wins::close_window(b, w);
        }
        "panel:open" => {
            let u = arg_str(a, 0);
            if !u.is_empty() {
                let how = arg_str(a, 1);
                if how == "here" {
                    go(b, &u);
                } else {
                    new_tab(b, Some(&u), false, how == "background");
                }
            }
        }
        _ => {}
    }
}

fn bookmark_add_or_update(b: &B, url: &str, title: &str, folder: &str) {
    let now = now_ms();
    let mut br = b.borrow_mut();
    if let Some(x) = br.bookmarks.iter_mut().find(|x| x["url"].as_str() == Some(url)) {
        x["deleted"] = json!(false);
        x["folder"] = json!(folder);
        x["updated"] = json!(now);
        if !title.is_empty() {
            x["title"] = json!(title);
        }
        if let Some(o) = x.as_object_mut() {
            o.remove("recycleBin");
        }
    } else {
        br.bookmarks.push(json!({"url": url, "title": if title.is_empty() { url } else { title }, "folder": folder, "added": now, "updated": now, "deleted": false}));
    }
}

fn bookmark_remove(b: &B, url: &str) {
    let now = now_ms();
    let mut br = b.borrow_mut();
    for x in br.bookmarks.iter_mut().filter(|x| x["url"].as_str() == Some(url)) {
        x["deleted"] = json!(true);
        x["updated"] = json!(now);
    }
}

pub fn invoke_pub(b: &B, ch: &str, a: &[Value]) -> Value {
    invoke(b, ch, a)
}

fn invoke(b: &B, ch: &str, a: &[Value]) -> Value {
    if ch == "dlpanel:open" {
        // the downloads button: a list of recent downloads under it (as in Edge), "See all" opens the page
        if b.borrow().mode.as_deref() == Some("dlpanel") || more::menu_just_closed() {
            hide_overlay(b, true);
            return json!(false);
        }
        let right = a.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
        let bottom = a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) + TAB_H;
        let (w, h) = size(b);
        let pw = 380.0;
        let x = (right - pw + 8.0).clamp(4.0, (w - pw - 4.0).max(4.0));
        let n = b.borrow().downloads.len().clamp(1, 7) as f64;
        show_overlay(b, "dlpanel", json!({"maxH": h - bottom - 12.0}), (x, bottom + 2.0, pw, (n * 62.0 + 110.0).min(h - bottom - 12.0)));
        return json!(true);
    }
    if ch == "dlpanel:list" {
        let br = b.borrow();
        return json!({"items": br.downloads.iter().rev().take(30).cloned().collect::<Vec<_>>(), "dir": save_dir(&br.settings)});
    }
    if ch == "dlpanel:all" {
        hide_overlay(b, false);
        new_tab(b, Some("my://downloads"), false, false);
        return json!(true);
    }
    if ch == "dlpanel:folder" {
        hide_overlay(b, false);
        let dir = save_dir(&b.borrow().settings);
        open_external(&dir);
        return json!(true);
    }
    if ch == "fx:whoosh" {
        // the download "whoosh" (as in the Linux build): a comet from the pointer into the downloads button,
        // drawn in the transparent overlay over the whole window; skipped while the overlay shows something else
        let (ex, ey) = (a.first().and_then(|v| v.as_f64()).unwrap_or(0.0), a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) + TAB_H);
        if b.borrow().mode.is_some() || ex <= 0.0 {
            return json!(false);
        }
        let (w, h) = size(b);
        let (mut sx, mut sy) = more::pointer(b);
        if sx < 0.0 || sy < 0.0 || sx > w || sy > h {
            (sx, sy) = (w / 2.0, h / 2.0);
        }
        show_overlay(b, "fx", json!({"sx": sx, "sy": sy, "ex": ex, "ey": ey}), (0.0, 0.0, w, h));
        // the overlay covers the whole page while it draws: never leave it there (it would swallow every click)
        let b2 = b.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(2500), move || {
            if b2.borrow().mode.as_deref() == Some("fx") {
                hide_overlay(&b2, false);
            }
        });
        return json!(true);
    }
    if ch == "fx:done" {
        if b.borrow().mode.as_deref() == Some("fx") {
            hide_overlay(b, false);
        }
        return json!(true);
    }
    if ch == "menu:pick" {
        let id = arg_str(a, 0);
        hide_overlay(b, true);
        let b2 = b.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1), move || menu_cmd(&b2, &id));
        return json!(true);
    }
    if let Some(v) = data::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = pw::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = vault::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = homenet::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = lock::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = addprofile::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = wizard::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = wallpaper::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = more::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = extra::invoke(b, ch, a) {
        return v;
    }
    match ch {
        "sync:status" => json!(sync::status(b)),
        "settings:get" => b.borrow().settings.clone(),
        "settings:set" => {
            let p = arg_str(a, 0);
            if let Some(v) = a.get(1) {
                data::apply_setting(b, &p, v.clone());
            }
            json!(true)
        }
        "themes:list" => {
            let br = b.borrow();
            json!({"presets": br.themes, "custom": br.settings["appearance"]["customThemes"], "current": br.settings["appearance"]["themeId"]})
        }
        "commands:list" => json!([]),
        "bookmark:popup-save" => {
            bookmark_add_or_update(b, &arg_str(a, 0), &arg_str(a, 1), arg_str(a, 2).trim());
            data::touch(b);
            json!({"ok": true})
        }
        "bookmark:popup-remove" => {
            bookmark_remove(b, &arg_str(a, 0));
            data::touch(b);
            json!(true)
        }
        "palette:query" => Value::Array(palette_items(&b.borrow(), &arg_str(a, 0))),
        "downloads:list" => Value::Array(b.borrow().downloads.clone()),
        "downloads:dir" => json!(downloads_dir()),
        "downloads:action" => {
            let id = a.first().and_then(|v| v.as_u64()).unwrap_or(0);
            let act = arg_str(a, 1);
            let path = b.borrow().downloads.iter().find(|d| d["id"].as_u64() == Some(id)).and_then(|d| d["path"].as_str().map(|s| s.to_string()));
            match (act.as_str(), path) {
                ("pause" | "resume" | "cancel", Some(p)) => {
                    if !dl::action(&p, &act) && act == "cancel" {
                        dl::progress(b, &p, 0, 0, "cancelled");
                    }
                }
                ("open", Some(p)) => open_external(&p),
                ("show", Some(p)) => {
                    #[cfg(windows)]
                    let _ = std::process::Command::new("explorer").arg(format!("/select,{p}")).spawn();
                    #[cfg(not(windows))]
                    open_external(&PathBuf::from(&p).parent().map(|x| x.to_string_lossy().to_string()).unwrap_or_default());
                }
                ("remove", _) => {
                    b.borrow_mut().downloads.retain(|d| d["id"].as_u64() != Some(id));
                    push(b);
                }
                ("removeAll", _) => {
                    b.borrow_mut().downloads.retain(|d| d["state"] == "progressing" || d["state"] == "paused");
                    push(b);
                }
                _ => {}
            }
            json!(true)
        }
        "app:versions" => {
            let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| strip_verbatim(d.to_path_buf())));
            // the installer puts it under %LOCALAPPDATA%\Programs
            let installed = dir.as_ref().is_some_and(|d| d.join("unins000.exe").exists());
            json!({"app": "rust-win", "version": env!("CARGO_PKG_VERSION"), "build": option_env!("MB_BUILD").unwrap_or("0"),
                   "data": data_dir().to_string_lossy(), "dir": dir.map(|d| d.to_string_lossy().to_string()).unwrap_or_default(),
                   "webview": wry::webview_version().unwrap_or_default(), "installed": installed})
        }
        "app:build-number" => json!(option_env!("MB_BUILD").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0)),
        "app:install-update" | "app:auto-install" => {
            update::install(b);
            json!({"ok": true})
        }
        "app:check-updates" => {
            update::check(b);
            json!(true)
        }
        "panel:state" => json!({"open": false}),
        "extensions:list" => json!([]),
        _ => Value::Null,
    }
}

// ---------------------------------------------------------------- events from the web views

fn on_event(b: &B, ev: Ev) {
    freeze::doing(match &ev {
        Ev::Tick => "idle".to_string(),
        Ev::Ipc { src, body, .. } => {
            // the channel only (never the arguments: they can hold typed text)
            let ch = serde_json::from_str::<Value>(body).ok().map(|m| format!("{} {}", m["k"].as_str().unwrap_or(""), m["ch"].as_str().unwrap_or(""))).unwrap_or_default();
            format!("ipc from {src}: {ch}")
        }
        Ev::Title { tab, .. } => format!("title of tab {tab}"),
        Ev::Load { src, started, .. } => format!("load {} in {src}", if *started { "started" } else { "finished" }),
        Ev::Open { opener, .. } => format!("new window from tab {opener}"),
        Ev::Proto { uri, .. } => format!("serving {}", from_engine(uri).split('?').next().unwrap_or("")),
        Ev::DlStart { .. } | Ev::DlDone { .. } | Ev::DlProgress { .. } => "download event".to_string(),
        Ev::Menu(id) => format!("menu {id}"),
        Ev::Wake => "timers (menu commands, delayed jobs)".to_string(),
        Ev::Remote(_) => "command line from another start".to_string(),
    });
    match ev {
        Ev::Tick => {}
        Ev::Wake => WAKE_POSTED.with(|w| w.set(None)),
        Ev::Ipc { src, uri, body } => {
            wins::route(b, &src);
            if debug() {
                // a typed password never goes into the log
                let shown = if body.contains("\"pw:captured\"") { "pw:captured (hidden)".to_string() } else { body.chars().take(200).collect::<String>() };
                eprintln!("ipc {src} {uri} {shown}");
            }
            ipc(b, &src, &uri, &body)
        }
        Ev::Proto { uri, resp } => {
            if debug() {
                eprintln!("proto {uri}");
            }
            answer_proto(b, &uri, resp)
        }
        Ev::Title { tab, title } => {
            wins::route(b, &format!("tab:{tab}"));
            let url = b.borrow().tabs.iter().find(|t| t.id == tab).map(|t| t.url.clone()).unwrap_or_default();
            // WebKit reports the address as the title until the page names itself
            let title = if from_engine(&title) == url { String::new() } else { title };
            with_tab(b, tab, |t| t.title = title.clone());
            if is_web(&url) && !title.is_empty() {
                let mut br = b.borrow_mut();
                if let Some(h) = br.history.iter_mut().rev().take(5).find(|h| h["url"].as_str() == Some(&url)) {
                    h["title"] = json!(title);
                }
            }
            push(b);
        }
        Ev::Load { src, started, url } => {
            wins::route(b, &src);
            if src.starts_with("tab:") {
                dl::log(&format!("load {src} {} {url}", if started { "started" } else { "finished" }));
            } else if debug() {
                eprintln!("load {src} {started} {url}");
            }
            let url = from_engine(&url);
            if wins::split_src(&src).0 == "lock" {
                if !started {
                    lock::lock_loaded(b);
                }
                return;
            }
            let Some(id) = src.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok()) else {
                // a chrome page finished loading: give it the state
                if !started && debug() {
                    let br = b.borrow();
                    let v = match wins::split_src(&src).0 { "tabs" => &br.tabs_v, "toolbar" => &br.tool_v, "status" => &br.status_v, _ => &br.overlay_v };
                    let _ = v.evaluate_script("window.ipc.postMessage(JSON.stringify({k:'err',m:'probe '+innerWidth+'x'+innerHeight+' bg='+getComputedStyle(document.body).backgroundColor+' tabs='+document.querySelectorAll('.tab').length+' txt='+document.body.innerText.slice(0,80)}))");
                }
                if !started {
                    layout(b);
                    push(b);
                }
                return;
            };
            let private = b.borrow().tabs.iter().find(|t| t.id == id).is_some_and(|t| t.private);
            // a site with another "Identify as" gets a fresh view, but only once its page has loaded: a link that
            // turns into a download (and redirects to another site) must not lose its view mid-download
            if !started && is_web(&url) {
                let have = b.borrow().tabs.iter().find(|t| t.id == id).map(|t| t.ua.clone());
                if let Some(have) = have {
                    if more::identity_for(b, &url) != have {
                        with_tab(b, id, |t| t.url = url.clone());
                        renew_view(b, id);
                        return;
                    }
                }
            }
            if started {
                pw::page_changed(b, id);
                with_tab(b, id, |t| {
                    t.loading = true;
                    t.url = url.clone();
                    t.readable = false;
                    t.reader_on = false;
                });
            } else {
                let (zoom, muted, view) = b.borrow().tabs.iter().find(|t| t.id == id).map(|t| (t.zoom, t.muted, t.view.clone())).unzip3();
                let view = view.flatten();
                with_tab(b, id, |t| {
                    t.loading = false;
                    t.url = url.clone();
                    t.note_visit(&url);
                });
                if let Some(v) = view {
                    if let Some(z) = zoom.filter(|z| (*z - 1.0).abs() > 0.01) {
                        let _ = v.zoom(z);
                    }
                    if muted == Some(true) {
                        v.run_js("document.querySelectorAll('video,audio').forEach(function(x){x.muted=true})");
                    }
                }
                if is_web(&url) && !private {
                    let dup = b.borrow().history.last().is_some_and(|h| h["url"].as_str() == Some(&url));
                    if !dup {
                        let title = b.borrow().tabs.iter().find(|t| t.id == id).map(|t| t.title.clone()).unwrap_or_default();
                        b.borrow_mut().history.push(json!({"url": url, "title": title, "time": now_ms()}));
                        schedule_save(b);
                    }
                }
                extra::detect_reader(b, id);
                thumbs::page_loaded(b, id);
            }
            push(b);
        }
        Ev::Open { url, opener } => {
            let bg = new_window_background(&b.borrow().settings, opener);
            new_tab(b, Some(&from_engine(&url)), false, bg);
        }
        Ev::DlStart { url, path } => {
            let id = {
                let mut br = b.borrow_mut();
                br.dl_next += 1;
                br.dl_next
            };
            let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            b.borrow_mut().downloads.push(json!({"id": id, "name": name, "url": url, "total": 0, "received": 0, "state": "progressing", "path": path.to_string_lossy(), "started": now_ms()}));
            push(b);
        }
        Ev::DlDone { url, path, ok } => {
            let p = path.map(|p| p.to_string_lossy().to_string());
            let size = p.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
            for x in b.borrow_mut().downloads.iter_mut().rev().filter(|x| x["state"] == "progressing" && (x["url"].as_str() == Some(&url) || p.as_deref().is_some_and(|p| x["path"].as_str() == Some(p)))).take(1) {
                x["state"] = json!(if ok { "completed" } else { "cancelled" });
                x["received"] = json!(size);
                x["total"] = json!(size);
            }
            push(b);
        }
        Ev::DlProgress { path, received, total, state } => {
            if state != "progressing" {
                dl::log(&format!("download -> {state} {received}/{total} {path}"));
            }
            dl::progress(b, &path, received, total, &state)
        }
        Ev::Menu(id) => {
            wins::use_focused(b);
            menu_cmd(b, &id)
        }
        Ev::Remote(args) => {
            wins::use_focused(b);
            {
                let br = b.borrow();
                br.win.set_minimized(false);
                br.win.set_visible(true);
                br.win.set_focus();
            }
            let urls: Vec<String> = args.into_iter().filter(|a| !a.starts_with('-')).collect();
            for u in urls {
                let n = normalize(&b.borrow().settings, &u);
                new_tab(b, Some(&n), false, false);
            }
        }
    }
}

trait Unzip3<A, B2, C> {
    fn unzip3(self) -> (Option<A>, Option<B2>, Option<C>);
}
impl<A, B2, C> Unzip3<A, B2, C> for Option<(A, B2, C)> {
    fn unzip3(self) -> (Option<A>, Option<B2>, Option<C>) {
        match self {
            Some((a, b, c)) => (Some(a), Some(b), Some(c)),
            None => (None, None, None),
        }
    }
}

// ---------------------------------------------------------------- start up

/// One copy per profile (two would fight over the web data folder): a later start hands its command line to
/// the running copy through a local socket named in `instance.lock` (port and a random key) and ends.
fn single_instance(data: &std::path::Path) -> Option<std::net::TcpListener> {
    use std::io::{Read, Write};
    let f = data.join("instance.lock");
    if let Some((port, key)) = std::fs::read_to_string(&f).ok().and_then(|t| {
        let mut it = t.split_whitespace();
        Some((it.next()?.parse::<u16>().ok()?, it.next()?.to_string()))
    }) {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        if let Ok(mut c) = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(400)) {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let _ = c.write_all(format!("{key}\n{}", args.join("\n")).as_bytes());
            let _ = c.shutdown(std::net::Shutdown::Write);
            let mut ok = String::new();
            let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = c.read_to_string(&mut ok);
            if ok.starts_with("ok") {
                std::process::exit(0);
            }
        }
    }
    let l = std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let key: String = vault::rand_bytes(16).iter().map(|x| format!("{x:02x}")).collect();
    homenet::write_private(&f, &format!("{} {key}", l.local_addr().ok()?.port()));
    let l2 = l.try_clone().ok()?;
    INSTANCE_KEY.with(|k| *k.borrow_mut() = key);
    Some(l2)
}

/// This copy is about to end and start again: the next one must not hand over to it.
pub fn release_instance() {
    let _ = std::fs::remove_file(data_dir().join("instance.lock"));
}

thread_local! {
    static INSTANCE_KEY: RefCell<String> = const { RefCell::new(String::new()) };
}

fn listen_instances(l: std::net::TcpListener, proxy: EventLoopProxy<Ev>) {
    use std::io::{Read, Write};
    let key = INSTANCE_KEY.with(|k| k.borrow().clone());
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut c = c;
            let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
            let mut t = String::new();
            let _ = (&c).take(64 * 1024).read_to_string(&mut t);
            let mut lines = t.split('\n');
            if lines.next() != Some(key.as_str()) {
                continue;
            }
            let args: Vec<String> = lines.filter(|x| !x.is_empty()).map(String::from).collect();
            let _ = proxy.send_event(Ev::Remote(args));
            let _ = c.write_all(b"ok");
        }
    });
}

fn main() {
    // a crash leaves its reason in mbrowser.log (More Tools > Open Log File); a GUI program has no console
    std::panic::set_hook(Box::new(|info| {
        let bt = std::backtrace::Backtrace::force_capture();
        dl::log(&format!("CRASH {info}\n{bt}"));
    }));
    wizard::finish_reset();
    let root = find_root();
    let data = data_dir();
    let instance = single_instance(&data);
    homenet::early_start(&data);
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    freeze::start(proxy.clone());
    {
        let p = Arc::new(Mutex::new(proxy.clone()));
        muda::MenuEvent::set_event_handler(Some(Arc::new(move |e: muda::MenuEvent| {
            let _ = p.lock().unwrap().send_event(Ev::Menu(e.id.0.clone()));
        })));
    }

    let mut event_loop = event_loop;
    let web_dir = data.join("web");
    let _ = std::fs::create_dir_all(&web_dir);
    let mut ctx = WebContext::new(Some(web_dir.clone()));
    // this profile's password, or "which profile?", before anything else opens
    if let Some(mode) = lock::gate_mode() {
        if !run_gate(&mut event_loop, &mut ctx, &root, mode, &proxy) {
            return;
        }
    }
    let frameless = {
        let s = read_json(&data.join("settings.json")).unwrap_or(json!({}));
        !s["appearance"]["nativeTitleBar"].as_bool().unwrap_or(false) && !std::env::args().any(|a| a == "--native-titlebar")
    };
    let prof = extra::profile_info(&extra::profile_id());
    let title = if extra::profile_id() == "default" { "mbrowser".to_string() } else { format!("mbrowser - {}", prof["name"].as_str().unwrap_or("")) };
    let mut wb = WindowBuilder::new().with_title(title).with_decorations(!frameless).with_inner_size(LogicalSize::new(1280.0, 820.0)).with_min_inner_size(LogicalSize::new(480.0, 360.0));
    {
        let s = read_json(&data.join("settings.json")).unwrap_or(json!({}));
        if let Some(icon) = png_icon(&icon_png(&root, s["appearance"]["icon"].as_str().unwrap_or(""))) {
            wb = wb.with_window_icon(Some(icon));
        }
    }
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowBuilderExtWindows;
        // the invisible frame around an undecorated window keeps edge resizing and the shadow
        wb = wb.with_undecorated_shadow(true);
    }
    let window = wb.build(&event_loop).expect("could not open a window");

    // settings: the defaults from the Electron version, with what was saved on top
    let mut settings: Value = serde_json::from_str(include_str!("../data/defaults.json")).unwrap_or(json!({}));
    if let Some(saved) = read_json(&data.join("settings.json")) {
        merge(&mut settings, &saved);
    }
    let themes: Vec<Value> = serde_json::from_str(include_str!("../data/themes.json")).unwrap_or_default();
    let bookmarks: Vec<Value> = read_json(&data.join("bookmarks.json")).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let history: Vec<Value> = read_json(&data.join("history.json")).and_then(|v| v.as_array().cloned()).unwrap_or_default();

    // private tabs: WebView2 InPrivate in the same data folder (a second folder would need the same browser
    // options as every other copy of the program using it); WebKitGTK makes its own ephemeral context
    #[cfg(windows)]
    let pctx = WebContext::new(Some(web_dir));
    #[cfg(not(windows))]
    let pctx = {
        let _ = web_dir;
        WebContext::new(None)
    };
    let s0 = window.inner_size().to_logical::<f64>(window.scale_factor());
    let (w, h) = (s0.width, s0.height);
    let mk = |ctx: &mut WebContext, src: &str, url: &str, r: Rect, vis: bool| make_view_raw(ctx, &window, &proxy, &root, None, src, url, false, true, r, vis, None);
    let tabs_v = mk(&mut ctx, "tabs", "my://chrome/ui.html?part=tabs", rect(0.0, 0.0, w, TAB_H), true);
    let tool_v = mk(&mut ctx, "toolbar", "my://chrome/ui.html?part=toolbar", rect(0.0, TAB_H, w, TOOL_H), true);
    let status_v = mk(&mut ctx, "status", "my://chrome/ui.html?part=status", rect(0.0, h - STATUS_H, w, STATUS_H), true);
    let overlay_v = mk(&mut ctx, "overlay", "my://chrome/overlay.html", rect(0.0, 0.0, 10.0, 10.0), false);
    let br = Br {
        win: window,
        tabs_v,
        tool_v,
        status_v,
        overlay_v,
        ctx,
        pctx,
        proxy: proxy.clone(),
        tabs: vec![],
        active: 0,
        next: 1,
        settings,
        bookmarks,
        history,
        downloads: vec![],
        closed: vec![],
        themes,
        root: root.clone(),
        data: data.clone(),
        mode: None,
        overlay_rect: (0.0, 0.0, 10.0, 10.0),
        suggest: vec![],
        sel: -1,
        typed: String::new(),
        push_pending: vec![],
        save_pending: false,
        dl_next: 0,
        menu: None,
        lock_v: None,
        frameless,
        x: Ext::default(),
        wid: 1,
        others: vec![],
        next_wid: 1,
    };
    let b: B = Rc::new(RefCell::new(br));
    #[cfg(windows)]
    THE_BR.with(|w| *w.borrow_mut() = Rc::downgrade(&b));
    {
        let mut br = b.borrow_mut();
        br.x.defaults = serde_json::from_str(include_str!("../data/defaults.json")).unwrap_or(json!({}));
        data::load_files(&mut br);
        note_dl_prefs(&br.settings);
    }
    extra::init_blocker(&b);
    vault::init(&b);
    sync::init(&b);
    homenet::init(&b);
    update::init(&b);

    // tabs: from the command line, else the last session, else a new tab
    let cli: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect();
    if !cli.is_empty() {
        for u in &cli {
            let n = normalize(&b.borrow().settings, u);
            new_tab(&b, Some(&n), false, false);
        }
    } else {
        let restore = std::env::args().any(|a| a == "--restore") || s_str(&b.borrow().settings, "general.startup") == "restore" || s_bool(&b.borrow().settings, "general.restore", false);
        let session = read_json(&data.join("session.json")).unwrap_or(json!({}));
        let saved = session["tabs"].as_array().cloned().unwrap_or_default();
        if restore && !saved.is_empty() {
            wins::restore_tabs(&b, &saved);
            // the other windows open once the event loop runs
            for w in session["windows"].as_array().map(|a| &a[1.min(a.len())..]).unwrap_or(&[]) {
                if let Some(t) = w["tabs"].as_array().filter(|t| !t.is_empty()) {
                    wins::request(wins::NewWin { tab: None, at: None, urls: t.clone(), private: false });
                }
            }
        } else {
            new_tab(&b, None, false, false);
        }
    }

    if std::env::args().any(|a| a == "--welcome") {
        wizard::open(&b);
    }
    if debug() {
        let bp = b.clone();
        glib::timeout_add_local(Duration::from_secs(3), move || {
            let br = bp.borrow();
            for v in [&br.tool_v, &br.tabs.iter().find(|t| t.id == br.active).and_then(|t| t.view.clone()).unwrap_or(br.tool_v.clone())] {
                let _ = v.evaluate_script("window.ipc.postMessage(JSON.stringify({k:'err',m:'focus '+document.hasFocus()+' '+(document.activeElement&&(document.activeElement.id||document.activeElement.tagName))}))");
            }
            glib::ControlFlow::Continue
        });
    }
    if let Some(l) = instance {
        listen_instances(l, proxy.clone());
    }
    #[cfg(target_os = "linux")]
    {
        let p = proxy.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(250));
            if p.send_event(Ev::Tick).is_err() {
                break;
            }
        });
    }
    let b2 = b.clone();
    let loop_proxy = proxy.clone();
    event_loop.run(move |event, target, control_flow| {
        let b = &b2;
        freeze::beat();
        // Our own work (timers, held-back events, new windows) runs only on our own posted events. tao also calls
        // this handler from inside window procedures (paint flushes while Windows delivers a sent message); making
        // a WebView2 view there never finishes (Tomas's freeze dumps: menu > Settings -> new_tab -> controller
        // creation waiting forever). A posted event runs from the plain message loop, like Ctrl+T does.
        let own_turn = matches!(event, Event::UserEvent(_));
        // Windows can call this while a WebView2 callback of ours is half way through (it pumps messages while
        // a view is made): the browser state is in use then, so keep the event for later instead of crashing
        // ("RefCell already mutably borrowed" in Tomas's logs)
        if NESTED.with(|n| n.get()) > 0 || b.try_borrow_mut().is_err() {
            match event {
                Event::UserEvent(ev) => DEFERRED.with(|d| d.borrow_mut().push(ev)),
                Event::WindowEvent { .. } => DEFERRED_LAYOUT.with(|d| d.set(true)),
                _ => {}
            }
            *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(15));
            return;
        }
        let waiting: Vec<Ev> = if own_turn { DEFERRED.with(|d| std::mem::take(&mut *d.borrow_mut())) } else { vec![] };
        for ev in waiting {
            on_event(b, ev);
        }
        if DEFERRED_LAYOUT.with(|d| d.replace(false)) {
            wins::for_each(b, || {
                layout(b);
                push(b);
            });
        }
        if let Event::WindowEvent { window_id, .. } = &event {
            wins::route_window(b, *window_id);
        }
        match event {
            Event::UserEvent(ev) => on_event(b, ev),
            // sizes given before the window was shown do not always stick (WebKitGTK): set them again
            Event::WindowEvent { event: WindowEvent::KeyboardInput { event: ref k, .. }, .. } if debug() => eprintln!("tao key {:?}", k.logical_key),
            Event::WindowEvent { event: WindowEvent::Focused(true), .. } => wins::focused(b),
            Event::NewEvents(tao::event::StartCause::Init) => {
                layout(b);
                let _ = b.borrow().overlay_v.set_visible(false);
            }
            Event::WindowEvent { event: WindowEvent::Resized(_), .. } | Event::WindowEvent { event: WindowEvent::ScaleFactorChanged { .. }, .. } => {
                layout(b);
                let mode = b.borrow().mode.clone();
                if mode.is_some() {
                    hide_overlay(b, false);
                }
                push(b);
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                let w = b.borrow().wid;
                wins::close_window(b, w);
            }
            _ => {}
        }
        if own_turn {
            freeze::doing("opening a window");
            wins::open_pending(target, b);
            freeze::doing("timers (menu commands, delayed jobs)");
            glib::run_due();
        }
        let next = glib::next_due();
        // something waits for our turn (a due timer, a held-back event, a window to open): post one
        let now = Instant::now();
        if next.is_some_and(|t| t <= now) || DEFERRED.with(|d| !d.borrow().is_empty()) || wins::has_pending() {
            WAKE_POSTED.with(|w| {
                // re-post if the last one got lost (tao drops events that arrive inside a nested message loop)
                if w.get().is_none_or(|t| now.duration_since(t) > Duration::from_millis(200)) {
                    w.set(Some(now));
                    let _ = loop_proxy.send_event(Ev::Wake);
                }
            });
        }
        // between passes the thread is in Windows' message loop (tao, WebView2, the shell): a freeze reported with
        // this label happened outside our handler, so only the minidump's stacks can say where
        freeze::doing("waiting for Windows between events (outside mbrowser's handler)");
        if QUIT.with(|q| q.get()) {
            update::apply_on_quit();
            *control_flow = ControlFlow::Exit;
            return;
        }
        *control_flow = match next {
            Some(t) => ControlFlow::WaitUntil(t.max(Instant::now() + Duration::from_millis(1))),
            None => ControlFlow::Wait,
        };
    });
}

/// gate.html in a small window of its own, before the browser: true = go on with this profile.
fn run_gate(event_loop: &mut tao::event_loop::EventLoop<Ev>, ctx: &mut WebContext, root: &std::path::Path, mode: &str, proxy: &EventLoopProxy<Ev>) -> bool {
    use tao::platform::run_return::EventLoopExtRunReturn;
    let mut wb = WindowBuilder::new().with_title("mbrowser").with_inner_size(LogicalSize::new(460.0, 640.0)).with_resizable(false);
    if let Some(icon) = png_icon(&icon_png(root, "")) {
        wb = wb.with_window_icon(Some(icon));
    }
    let Ok(win) = wb.build(event_loop) else { return true };
    let p = Arc::new(Mutex::new(proxy.clone()));
    let mut vb = WebViewBuilder::new_with_web_context(ctx)
        .with_html(lock::gate_html(root, mode))
        .with_bounds(rect(0.0, 0.0, 460.0, 640.0))
        .with_ipc_handler(move |req: http::Request<String>| {
            let _ = p.lock().unwrap().send_event(Ev::Ipc { src: "gate".into(), uri: String::new(), body: req.body().clone() });
        });
    #[cfg(windows)]
    {
        use wry::WebViewBuilderExtWindows;
        vb = vb.with_additional_browser_args(browser_args());
    }
    #[cfg(target_os = "linux")]
    let view = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        vb.build_gtk(win.default_vbox().expect("gtk box"))
    };
    #[cfg(not(target_os = "linux"))]
    let view = vb.build_as_child(&win);
    let Ok(view) = view else { return true };
    let mut result: Option<bool> = None;
    event_loop.run_return(|event, _, cf| {
        *cf = ControlFlow::Wait;
        match event {
            Event::UserEvent(Ev::Ipc { src, body, .. }) if src == "gate" => {
                let Ok(m) = serde_json::from_str::<Value>(&body) else { return };
                let args: Vec<Value> = m["a"].as_array().cloned().unwrap_or_default();
                let (v, done) = lock::gate_call(m["ch"].as_str().unwrap_or(""), &args);
                if m["k"] == "i" {
                    let _ = view.evaluate_script(&format!("window.__res({},{v});", m["id"].as_u64().unwrap_or(0)));
                }
                if let Some(d) = done {
                    result = Some(d);
                    *cf = ControlFlow::Exit;
                }
            }
            Event::WindowEvent { event: WindowEvent::Resized(sz), .. } => {
                let l: LogicalSize<f64> = sz.to_logical(win.scale_factor());
                let _ = view.set_bounds(rect(0.0, 0.0, l.width, l.height));
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                result = Some(false);
                *cf = ControlFlow::Exit;
            }
            _ => {}
        }
    });
    drop(view);
    drop(win);
    result.unwrap_or(false)
}

/// A window icon from PNG bytes (the program icon picked in Settings > Appearance).
pub fn png_icon(png: &[u8]) -> Option<tao::window::Icon> {
    if let Ok(img) = image::load_from_memory(png) {
        let img = img.resize(256, 256, image::imageops::FilterType::Lanczos3).to_rgba8();
        let (w, h) = img.dimensions();
        if let Ok(i) = tao::window::Icon::from_rgba(img.into_raw(), w, h) {
            return Some(i);
        }
    }
    #[cfg(windows)]
    {
        use tao::platform::windows::IconExtWindows;
        return tao::window::Icon::from_resource(1, None).ok();
    }
    #[cfg(not(windows))]
    None
}

/// The PNG of a program icon kind (appearance.icon; white M by default).
pub fn icon_png(root: &std::path::Path, kind: &str) -> Vec<u8> {
    let f = match kind {
        "" | "white-m" => "assets/icons/white-m-128.png".to_string(),
        "classic" => "assets/icon.png".to_string(),
        k => format!("assets/icons/{k}-128.png"),
    };
    std::fs::read(root.join(f)).or_else(|_| std::fs::read(root.join("assets/icon.png"))).unwrap_or_default()
}
