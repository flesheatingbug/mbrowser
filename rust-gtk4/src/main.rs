//! mbrowser-gtk4: the mbrowser desktop browser on GTK 4 + WebKitGTK 6.
//!
//! The tab strip, toolbar, address bar (with its suggestions), find bar, bookmark popup and menus are native GTK
//! widgets. The browser's own pages (my://settings, my://bookmarks, my://history ...) are the same HTML files the
//! Electron version uses; they talk to the program through `window.browser`, which a small shim turns into
//! messages to Rust (`{k:'s'|'i', ch, a, src, id}` on the `ipc` handler, answers via `window.__res`).
//!
//! Rule: keep `RefCell` borrows short and never hold one across a GTK call that can emit a signal.

mod data;
mod extra;
mod icons;
mod gestures;
mod split;
mod sync;
mod update;
mod vault;
mod pwui;
mod ctxmenu;
mod tablist;
mod lock;
mod wallpaper;
mod siteinfo;
mod favicons;
mod wizard;
mod addprofile;
mod thumbs;
mod dlpanel;
mod homenet;
mod translate;
mod mitm;
mod log;

use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use webkit6::prelude::*;
use webkit6::{
    LoadEvent, NetworkSession, UserContentInjectedFrames, UserContentManager, UserScript, UserScriptInjectionTime, WebContext, WebView,
};

// ---------------------------------------------------------------- state

#[derive(Clone)]
struct TabW {
    root: gtk::Box,
    icon: gtk::Image,
    glyph: gtk::DrawingArea,
    spin: gtk::Spinner,
    label: gtk::Label,
    audio: gtk::Button,
    close: gtk::Button,
}

struct Tab {
    id: u32,
    view: WebView,
    title: String,
    url: String,
    loading: bool,
    progress: f64,
    pinned: bool,
    private: bool,
    muted: bool,
    hover: String,
    custom: Option<String>,
    group: Option<String>,
    readable: bool,
    reader_on: bool,
    /// the window the tab is in
    win: u32,
    /// the tab a link was opened from: Back on the first page closes this tab and returns there
    opener: Option<u32>,
    /// restored in the background and not loaded yet (tabs.lazyBackground)
    pending: Option<String>,
    /// what is under the mouse (for the gesture context menu): image address, editable field, selected text
    hit_img: String,
    hit_edit: bool,
    w: TabW,
}

/// One browser window. `Br.ui` / `Br.active` mirror the focused one (`Br.cur`).
struct Win {
    id: u32,
    ui: Rc<Ui>,
    active: u32,
    strip_order: Vec<u32>,
    tool_key: String,
    private: bool,
    /// tabs shown side by side (split view), left to right
    split: Vec<u32>,
    split_root: Option<gtk::Widget>,
    split_cols: Vec<(u32, gtk::Box)>,
}

/// A tab being dragged: who took the drop, and the stack dwell (0.7 s over the middle of another tab).
#[derive(Default)]
pub struct DragSt {
    pub src: Option<u32>,
    pub taken: bool,
    pub user_cancel: bool,
    pub dwell: Option<(u32, bool, u64)>,
    pub token: u64,
}

#[derive(Default)]
struct Ext {
    folders: Vec<String>,
    notes: Vec<Value>,
    hbin: Vec<Value>,
    /// history removed here (or heard of from the server): {url, time, at, del, sent}, history-del.json
    hdel: Vec<Value>,
    defaults: Value,
    b_rev: i64,
    h_rev: i64,
    h_pushed: f64,
    sync_status: String,
    sync_timer: bool,
    syncing: bool,
    remote_tabs: Value,
    filter: Option<String>,
    /// each tab's content manager and the blocker script added to it, so a blocker change reaches open tabs
    filters: Vec<(u32, UserContentManager, Option<UserScript>)>,
    /// folded sections of the All Tabs list
    tl_fold: std::collections::HashSet<String>,
    /// set while refresh moves the status-bar zoom slider
    st_guard: bool,
    /// running downloads, to cancel them
    dl_objs: Vec<(u64, webkit6::Download)>,
    /// last pointer position over the page (window coordinates), where the download "whoosh" starts
    last_ptr: Option<(u32, f64, f64)>,
    /// engine picked in the address bar for the next search only (unless search.rememberSwitched)
    engine_temp: Option<String>,
    /// a new tab whose speed dial should leave the cursor in the address bar once it has loaded
    focus_url_tab: Option<u32>,
    /// the password vault, and how its last sync went ({state, message})
    vault: vault::Vault,
    vault_sync: Value,
    vault_ver: Value,
    vault_hash: String,
    /// a login that was just typed, waiting for the "Save password?" answer
    pw_pending: Option<pwui::Pending>,
    /// no fill list until then (ms), right after filling
    pw_suppress: u64,
    /// home network mode (proxy port, on/off, set up)
    home: homenet::Home,
}

/// Handles to the native widgets (cheap to clone out of the state before touching them).
struct Ui {
    win: gtk::Window,
    strip: gtk::Box,
    strip_scroll: gtk::ScrolledWindow,
    plus: gtk::Button,
    toolbar: gtk::Box,
    back: gtk::Button,
    fwd: gtk::Button,
    reload: gtk::Button,
    home: gtk::Button,
    shield: gtk::Button,
    star: gtk::Button,
    dl: gtk::Button,
    profile: gtk::Button,
    reader: gtk::Button,
    menu: gtk::Button,
    maxi: gtk::Button,
    urlbox: gtk::Box,
    /// the address bar with its loading fill on top
    urlwrap: gtk::Overlay,
    url_prog: gtk::DrawingArea,
    sec: gtk::DrawingArea,
    eng: gtk::Button,
    url: gtk::Entry,
    stack: gtk::Stack,
    over: gtk::Overlay,
    drop_zone: gtk::Box,
    tl_btn: gtk::Button,
    progress: gtk::ProgressBar,
    hover: gtk::Label,
    sug_pop: gtk::Popover,
    sug_list: gtk::ListBox,
    find_rev: gtk::Revealer,
    find_entry: gtk::SearchEntry,
    find_count: gtk::Label,
    bm_pop: gtk::Popover,
    bm_head: gtk::Label,
    bm_title: gtk::Entry,
    bm_folder: gtk::DropDown,
    bm_folders: gtk::StringList,
    bm_new: gtk::Entry,
    status: gtk::Box,
    st_cog: gtk::Button,
    st_lock: gtk::Button,
    st_home: gtk::Button,
    /// status-bar shortcut to the sync server's web page (shown when a server is set)
    st_dash: gtk::Button,
    st_hist: gtk::Button,
    st_bm: gtk::Button,
    st_notes: gtk::Button,
    drag_area: gtk::WindowHandle,
    st_text: gtk::Label,
    st_dl: gtk::Button,
    st_zoom: gtk::Scale,
    st_pct: gtk::Button,
    st_tabs: gtk::Label,
    st_time: gtk::Label,
    upd_rev: gtk::Revealer,
    upd_label: gtk::Label,
    upd_go: gtk::Button,
    upd_later: gtk::Button,
}

pub struct Br {
    ui: Rc<Ui>,
    wins: Vec<Win>,
    cur: u32,
    next_win: u32,
    css: gtk::CssProvider,
    zooms: std::collections::HashMap<String, f64>,
    ctx: WebContext,
    ns: NetworkSession,
    pns: NetworkSession,
    tabs: Vec<Tab>,
    active: u32,
    next: u32,
    settings: Value,
    bookmarks: Vec<Value>,
    history: Vec<Value>,
    downloads: Vec<Value>,
    /// recently closed tabs ({url, title}), newest last, kept across restarts (closed.json)
    closed: Vec<Value>,
    drag: DragSt,
    /// a mouse gesture in progress: tab, start point, last point, directions
    gest: Option<(u32, f64, f64, f64, f64, String)>,
    themes: Vec<Value>,
    root: PathBuf,
    data: PathBuf,
    suggest: Vec<Value>,
    sel: i64,
    typed: String,
    url_focus: bool,
    url_dirty: bool,
    url_guard: bool,
    push_pending: bool,
    save_pending: bool,
    dl_next: u64,
    hook: Hook,
    css_key: String,
    prof_name: String,
    /// this profile's colour and avatar (photo data URL or emoji)
    prof_av: (String, String),
    upd: update::Upd,
    x: Ext,
}

pub type B = Rc<RefCell<Br>>;
type Hook = Rc<RefCell<Option<B>>>;

thread_local! {
    static MAIN: RefCell<Option<glib::MainLoop>> = const { RefCell::new(None) };
}

pub fn quit() {
    MAIN.with(|m| {
        if let Some(l) = m.borrow().as_ref() {
            l.quit();
        }
    });
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Run a script in a view and ignore the result.
trait Js {
    fn run_js(&self, s: &str);
}
impl Js for WebView {
    fn run_js(&self, s: &str) {
        self.evaluate_javascript(s, None, None, None::<&gio::Cancellable>, |_| {});
    }
}

// ---------------------------------------------------------------- files and settings

fn find_root() -> PathBuf {
    let mut c: Vec<PathBuf> = vec![];
    if let Ok(p) = std::env::var("MBROWSER_ASSETS") {
        c.push(PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            c.push(d.join("../share/mbrowser"));
            c.push(d.join("../../.."));
            c.push(d.join("../../../.."));
        }
    }
    if let Ok(d) = std::env::current_dir() {
        c.push(d.clone());
        c.push(d.join(".."));
    }
    for p in c {
        if p.join("pages/settings.html").exists() {
            return p.canonicalize().unwrap_or(p);
        }
    }
    PathBuf::from(".")
}

fn read_json(p: &std::path::Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

fn write_json(p: &std::path::Path, v: &Value) {
    let _ = std::fs::write(p, v.to_string());
}

fn merge(base: &mut Value, over: &Value) {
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

fn set_path(root: &mut Value, path: &str, val: Value) {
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

fn s_str(s: &Value, path: &str) -> String {
    let mut c = s;
    for p in path.split('.') {
        c = &c[p];
    }
    c.as_str().unwrap_or("").to_string()
}

fn s_bool(s: &Value, path: &str, dflt: bool) -> bool {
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
// history at 20,000 entries) froze the window for 30-40 ms each time.

enum WriteJob {
    Files(Vec<(PathBuf, String)>),
    /// answered once every job before it is written
    Flush(std::sync::mpsc::Sender<()>),
}

/// Hash of the text last written to each file.
static WRITTEN: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, u64>>> = std::sync::Mutex::new(None);

fn text_hash(t: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

fn writer() -> std::sync::mpsc::Sender<WriteJob> {
    static TX: std::sync::OnceLock<std::sync::Mutex<std::sync::mpsc::Sender<WriteJob>>> = std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<WriteJob>();
        std::thread::spawn(move || {
            for job in rx {
                match job {
                    WriteJob::Files(files) => {
                        for (p, text) in files {
                            if std::fs::write(&p, &text).is_ok() {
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
        std::sync::Mutex::new(tx)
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
    write_files(state_files(br), true);
}

fn state_files(br: &Br) -> Vec<(PathBuf, String)> {
    let mut out = vec![];
    let mut put = |name: &str, text: String| out.push((br.data.join(name), text));
    put("settings.json", br.settings.to_string());
    put("bookmarks.json", serde_json::to_string(&br.bookmarks).unwrap_or_default());
    let h = br.history.len().saturating_sub(20000);
    put("history.json", serde_json::to_string(&br.history[h..]).unwrap_or_default());
    let zooms: Map<String, Value> = br.zooms.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    put("zoom.json", Value::Object(zooms).to_string());
    // every regular window with its tabs (private windows and tabs are never saved)
    let wins: Vec<Value> = br
        .wins
        .iter()
        .filter(|w| !w.private)
        .map(|w| {
            let kept: Vec<&Tab> = br.tabs.iter().filter(|t| t.win == w.id && !t.private && (is_web(&t.url) || t.pending.is_some())).collect();
            let tabs: Vec<Value> = kept
                .iter()
                .map(|t| {
                    let url = t.pending.clone().unwrap_or_else(|| t.url.clone());
                    json!({"url": url, "pinned": t.pinned, "title": t.custom, "t": t.title, "active": t.id == w.active, "group": t.group, "split": w.split.contains(&t.id)})
                })
                .collect();
            json!({"tabs": tabs})
        })
        .filter(|w| w["tabs"].as_array().is_some_and(|a| !a.is_empty()))
        .collect();
    // written even when nothing is left (only a speed dial open), so the next start does not bring back tabs that
    // were closed
    let first = wins.first().map(|w| w["tabs"].clone()).unwrap_or(json!([]));
    put("session.json", json!({"tabs": first, "windows": wins}).to_string());
    let n = br.closed.len().saturating_sub(50);
    put("closed.json", serde_json::to_string(&br.closed[n..]).unwrap_or_default());
    let fold: Vec<&String> = br.x.tl_fold.iter().collect();
    put("tablist.json", json!({"fold": fold}).to_string());
    out
}

/// Remember a closed tab for Reopen Closed Tab and the All Tabs list.
fn remember_closed(br: &mut Br, url: &str, title: &str) {
    br.closed.push(json!({"url": url, "title": title}));
    if br.closed.len() > 50 {
        br.closed.remove(0);
    }
}

fn schedule_save(b: &B) {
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

fn is_scheme_url(t: &str) -> bool {
    match t.find("://") {
        Some(i) if i > 0 => t[..i].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) && t.chars().next().is_some_and(|c| c.is_ascii_alphabetic()),
        _ => false,
    }
}

fn host_port(t: &str) -> bool {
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

fn pct(s: &str) -> String {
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

fn normalize(s: &Value, input: &str) -> String {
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

fn host_of(url: &str) -> String {
    url.split("://").nth(1).unwrap_or("").split(['/', '?', '#']).next().unwrap_or("").to_string()
}

fn is_web(u: &str) -> bool {
    u.starts_with("http://") || u.starts_with("https://")
}

// ---------------------------------------------------------------- the my:// scheme and the page shim

fn shim(src: &str, preload: &str) -> String {
    format!(
        r#"(function(){{
if(location.protocol!=='my:'||window.__mbshim)return;window.__mbshim=1;
var SRC={src:?},L={{}},P={{}},sub=window!==window.top,n=sub?Math.floor(Math.random()*1e9):0;
function fwd(o){{for(var k=0;k<window.frames.length;k++){{try{{window.frames[k].postMessage(o,'*')}}catch(e){{}}}}}}
function post(o){{try{{window.webkit.messageHandlers.ipc.postMessage(JSON.stringify(o))}}catch(e){{}}}}
var ipcRenderer={{
 send:function(ch){{post({{k:'s',ch:ch,a:Array.prototype.slice.call(arguments,1),src:SRC}})}},
 invoke:function(ch){{var a=Array.prototype.slice.call(arguments,1);return new Promise(function(r){{var i=++n;P[i]=r;post({{k:'i',id:i,ch:ch,a:a,src:SRC}})}})}},
 on:function(ch,cb){{(L[ch]=L[ch]||[]).push(cb)}}
}};
var webFrame={{insertCSS:function(){{}},executeJavaScript:function(){{}},setZoomFactor:function(){{}}}};
var process={{argv:[],platform:'linux',versions:{{chrome:'130.0.0.0'}},getSystemVersion:function(){{return '6.0.0'}}}};
function emit(ch,args){{(L[ch]||[]).forEach(function(f){{try{{f.apply(null,[{{}}].concat(args))}}catch(e){{console.error(e)}}}});fwd({{__mbemit:ch,args:args}})}}
function res(i,v){{var r=P[i];if(r){{delete P[i];r(v)}}else fwd({{__mbres:i,v:v}})}}
// my:// pages shown in an iframe (Settings > Profiles, Passwords, Import): answers arrive in the top page and are passed down
if(sub)window.addEventListener('message',function(e){{if(e.source!==window.parent||!e.data)return;var d=e.data;if('__mbres' in d)res(d.__mbres,d.v);else if('__mbemit' in d)emit(d.__mbemit,d.args)}});
else{{window.__emit=emit;window.__res=res}}
function require(){{return {{contextBridge:{{exposeInMainWorld:function(k,o){{window[k]=o}}}},ipcRenderer:ipcRenderer,webFrame:webFrame}}}}
(function(){{
{preload}
}})();
}})();"#
    )
}

// Web pages should see what Firefox/Chrome would show them, not WebKit-only (Safari/iOS) signals:
// - navigator.vendor is "Apple Computer, Inc." whatever the user agent says; make it and productSub match the UA.
// - ManagedMediaSource is Safari 17's streaming API; players that find it take their Safari path.
// A live video site played one slow 360p stream with no quality menu while Vivaldi offered several.
// Only on http(s) pages; our own pages keep everything. MB_KEEP_WEBKIT=1 turns it off.
const WEB_PARITY: &str = r#"(function(){try{if(!/^https?:$/.test(location.protocol))return;
var u=navigator.userAgent,v=null,p=null;
if(/ Firefox\//.test(u)){v='';p='20100101'}else if(/ Chrome\//.test(u)){v='Google Inc.';p='20030107'}
if(v!==null){var N=Navigator.prototype;
Object.defineProperty(N,'vendor',{get:function(){return v},configurable:true,enumerable:true});
Object.defineProperty(N,'productSub',{get:function(){return p},configurable:true,enumerable:true})}
if(/ (Firefox|Chrome)\//.test(u)){
if(window.MediaSource&&window.ManagedMediaSource){try{delete window.ManagedMediaSource}catch(e){}}}
}catch(e){}})();"#;

// MB_NETLOG=1: every fetch/XHR of a web page is printed to the terminal as "MBNET <method> <status> <ms> <host/path>"
// (query strings cut off: they can hold sign-in tokens), plus the start of the answer for errors. For sites whose
// video or data requests fail only here, without asking the user to read the Web Inspector.
const NET_LOG: &str = r#"(function(){if(!/^https?:$/.test(location.protocol))return;var top=window===window.top?'top':'frame';
function short(u){try{var x=new URL(u,location.href);return x.host+x.pathname}catch(e){return String(u).split('?')[0]}}
function recheck(u,st){try{if((st>=400||st==='failed')&&/\.(m3u8|mpd|m4s|ts|mp4)(\?|$)/.test(new URL(u,location.href).pathname+'?'))window.webkit.messageHandlers.mbnet.postMessage(JSON.stringify({u:new URL(u,location.href).href,o:location.origin,ua:navigator.userAgent}))}catch(e){}}
function log(m,st,t0,u,body,extra){recheck(u,st);console.log('MBNET '+top+' '+m+' '+st+' '+Math.round(performance.now()-t0)+'ms '+short(u)+(extra?' '+extra:'')+(body?' :: '+String(body).replace(/\s+/g,' ').slice(0,160):''))}
var X=XMLHttpRequest.prototype,o=X.open,sd=X.send;X.open=function(m,u){this.__mb={m:m,u:u};return o.apply(this,arguments)};
X.send=function(){var x=this,i=x.__mb||{},t0=performance.now();
x.addEventListener('loadend',function(){var b='';if(x.status>=400||x.status===0){try{b=x.responseType===''||x.responseType==='text'?x.responseText:''}catch(e){}}
log('XHR '+i.m,x.status||'failed',t0,i.u,b,(x.withCredentials?'cred ':'')+(x.timeout?'timeout='+x.timeout:''))});return sd.apply(this,arguments)};
var f=window.fetch;if(f)window.fetch=function(a,init){var u=a&&a.url||a,m=(init&&init.method)||(a&&a.method)||'GET',t0=performance.now();
return f.apply(this,arguments).then(function(r){if(r.status>=400)r.clone().text().then(function(b){log('fetch '+m,r.status,t0,u,b)},function(){log('fetch '+m,r.status,t0,u)});else log('fetch '+m,r.status,t0,u);return r},
function(e){log('fetch '+m,'failed',t0,u,String(e));throw e})};
window.addEventListener('error',function(e){var el=e.target;if(el&&el!==window&&(el.src||el.href))console.log('MBNET '+top+' load-error '+el.tagName+' '+short(el.src||el.href))},true);
console.log('MBNET '+top+' page '+short(location.href)+' ua='+navigator.userAgent)})();"#;

/// MB_NETLOG: a video request the page could not load is fetched again from here (rustls, plain HTTP/1.1) with the
/// same user agent, Origin and Referer, over IPv4 and IPv6 separately, and without Origin/Referer. If these work while
/// WebKit's did not, WebKit's request differs (headers, TLS); if only one address family works, the stream token is
/// tied to the address the site saw.
fn net_recheck(msg: &str) {
    let Ok(v) = serde_json::from_str::<Value>(msg) else { return };
    let (Some(u), Some(o), Some(ua)) = (v["u"].as_str(), v["o"].as_str(), v["ua"].as_str()) else { return };
    let short = u.split('?').next().unwrap_or(u).to_string();
    for (label, fam, hdrs) in [("any", 0u8, true), ("ipv4", 4, true), ("ipv6", 6, true), ("no-origin", 0, false)] {
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(15))
            .resolver(move |addr: &str| -> std::io::Result<Vec<std::net::SocketAddr>> {
                use std::net::ToSocketAddrs;
                Ok(addr.to_socket_addrs()?.filter(|a| fam == 0 || (fam == 4 && a.is_ipv4()) || (fam == 6 && a.is_ipv6())).collect())
            })
            .build();
        let mut r = agent.get(u).set("User-Agent", ua).set("Accept", "*/*");
        if hdrs {
            r = r.set("Origin", o).set("Referer", &format!("{o}/"));
        }
        let out = match r.call() {
            Ok(resp) => format!("{} {}", resp.status(), resp.into_string().unwrap_or_default().chars().take(60).collect::<String>().replace('\n', " ")),
            Err(ureq::Error::Status(c, resp)) => format!("{c} {}", resp.into_string().unwrap_or_default().chars().take(60).collect::<String>().replace('\n', " ")),
            Err(e) => format!("error {}", e.to_string().replace(u, &short).chars().take(100).collect::<String>()),
        };
        println!("MBNET recheck {label} {short} -> {out}");
    }
}

// Tells mitm::auto_add when a video playlist or segment request of an https page is refused (401/403): the sign of
// a site whose bot check rejects WebKit's connection (its viewing tokens are refused). Once per page.
const AUTO_JS: &str = r#"(function(){if(location.protocol!=='https:')return;var sent=false;
function check(u,st){if(sent||(st!==401&&st!==403))return;try{var p=new URL(u,location.href).pathname;if(!/\.(m3u8|mpd|m4s|ts)$/.test(p))return;sent=true;
window.webkit.messageHandlers.mbauto.postMessage(location.hostname)}catch(e){}}
var X=XMLHttpRequest.prototype,o=X.open,sd=X.send;X.open=function(m,u){this.__mba=u;return o.apply(this,arguments)};
X.send=function(){var x=this;x.addEventListener('loadend',function(){check(x.__mba,x.status)});return sd.apply(this,arguments)};
var f=window.fetch;if(f)window.fetch=function(a){var u=a&&a.url||a;return f.apply(this,arguments).then(function(r){check(u,r.status);return r})}})();"#;

fn make_ucm(hook: &Hook, id: u32, root: &PathBuf) -> UserContentManager {
    let ucm = UserContentManager::new();
    // read once: an AppImage started by another one can lose its files when the first one quits
    static PRE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let pre = PRE.get_or_init(|| std::fs::read_to_string(root.join("page-preload.js")).unwrap_or_default());
    let code = shim(&format!("tab:{id}"), pre);
    ucm.add_script(&UserScript::new(&code, UserContentInjectedFrames::AllFrames, UserScriptInjectionTime::Start, &[], &[]));
    if std::env::var_os("MB_KEEP_WEBKIT").is_none() {
        ucm.add_script(&UserScript::new(WEB_PARITY, UserContentInjectedFrames::AllFrames, UserScriptInjectionTime::Start, &[], &[]));
    }
    if std::env::var_os("MB_NETLOG").is_some() {
        ucm.add_script(&UserScript::new(NET_LOG, UserContentInjectedFrames::AllFrames, UserScriptInjectionTime::Start, &[], &[]));
        ucm.register_script_message_handler("mbnet", None);
        ucm.connect_script_message_received(Some("mbnet"), |_, v| {
            let t = v.to_str().to_string();
            std::thread::spawn(move || net_recheck(&t));
        });
    }
    // MB_AUTO_TEST=1 (sandbox test only): any 4xx counts and the page asks for a missing playlist itself
    let auto = if std::env::var_os("MB_AUTO_TEST").is_some() {
        AUTO_JS.replace("(st!==401&&st!==403)", "st<400").replace("location.protocol!=='https:'", "false").replace("})();", ";setTimeout(function(){fetch('/mb-auto-test.m3u8')},1500)})();")
    } else {
        AUTO_JS.to_string()
    };
    ucm.add_script(&UserScript::new(&auto, UserContentInjectedFrames::AllFrames, UserScriptInjectionTime::Start, &[], &[]));
    ucm.register_script_message_handler("mbauto", None);
    {
        let hook = hook.clone();
        ucm.connect_script_message_received(Some("mbauto"), move |_, v| {
            let host = v.to_str().to_string();
            let b = hook.borrow().clone();
            if let Some(b) = b {
                glib::idle_add_local_once(move || {
                    if std::env::var_os("MB_NETLOG").is_some() {
                        println!("MBNET refused video on {host}");
                    }
                    // only for the page this tab shows now, and once: reloading through the new connection
                    let url = b.borrow().tabs.iter().find(|t| t.id == id).map(|t| t.url.clone()).unwrap_or_default();
                    if extra::site_key(&url) == host.trim_start_matches("www.") && mitm::auto_add(&b, &host) {
                        if let Some(v) = tab_view(&b, id) {
                            v.reload();
                        }
                    }
                });
            }
        });
    }
    ucm.register_script_message_handler("ipc", None);
    pwui::attach(hook, id, &ucm);
    translate::attach(hook, id, &ucm);
    let hook = hook.clone();
    ucm.connect_script_message_received(Some("ipc"), move |_, v| {
        let text = v.to_str().to_string();
        let b = hook.borrow().clone();
        if let Some(b) = b {
            // answer outside the signal so a page that asks something while loading cannot re-enter us
            glib::idle_add_local_once(move || ipc(&b, id, &text));
        }
    });
    ucm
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
    let path = path.split(['?', '#']).next().unwrap_or("/");
    // my://settings#profiles, my://dialicon?u=…
    let host = host.split(['?', '#']).next().unwrap_or("");
    let br = b.borrow();
    let root = br.root.clone();
    let read = |p: PathBuf| std::fs::read(p).ok();
    let nf = (b"Not found".to_vec(), "text/plain");
    if path.contains("..") {
        return nf;
    }
    match host {
        "assets" => {
            if path == "/theme.css" {
                return (theme_css(&br).into_bytes(), "text/css");
            }
            if path == "/common.css" {
                return read(root.join("pages/common.css")).map(|d| (d, "text/css")).unwrap_or(nf);
            }
            if path == "/logo.png" {
                // the program icon, as in Electron; white ones would vanish on light themes, so blue there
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
            nf
        }
        "thumb" => {
            drop(br);
            thumbs::serve_thumb(b, uri).map(|d| (d, "image/jpeg")).unwrap_or(nf)
        }
        "wallpaper" => {
            let id = path.trim_start_matches('/').to_string();
            drop(br);
            wallpaper::serve(b, &root, &id).unwrap_or(nf)
        }
        h if PAGES.contains(&h) => read(root.join(format!("pages/{h}.html"))).map(|d| (d, "text/html; charset=utf-8")).unwrap_or(nf),
        _ => nf,
    }
}

fn register_scheme(ctx: &WebContext, hook: &Hook) {
    if let Some(sm) = ctx.security_manager() {
        sm.register_uri_scheme_as_secure("my");
        sm.register_uri_scheme_as_cors_enabled("my");
    }
    let hook = hook.clone();
    ctx.register_uri_scheme("my", move |req| {
        let uri = req.uri().map(|s| s.to_string()).unwrap_or_default();
        let b = hook.borrow().clone();
        if let (Some(b), true) = (&b, uri.starts_with("my://dialicon")) {
            thumbs::dialicon(b, req, &uri);
            return;
        }
        let (data, mime) = match b {
            Some(b) => serve_my(&b, &uri),
            None => (b"starting".to_vec(), "text/plain"),
        };
        let len = data.len() as i64;
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
        // my://start fetches my://dialicon (another host, so another origin): allow it
        let resp = webkit6::URISchemeResponse::new(&stream, len);
        resp.set_content_type(mime);
        let h = webkit6::soup::MessageHeaders::new(webkit6::soup::MessageHeadersType::Response);
        h.append("Access-Control-Allow-Origin", "*");
        resp.set_http_headers(h);
        req.finish_with_response(&resp);
    });
}

// ---------------------------------------------------------------- theme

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

/// Colours for the internal pages ("system" uses the mbrowser theme there).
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

const BASE_CSS: &str = r#"
.mb-titlebar { padding: 4px 4px 0 4px; min-height: 38px; }
.mb-strip { padding: 0 2px; }
.mb-tab { padding: 0 3px 0 10px; min-height: 34px; border-radius: 9px 9px 0 0; margin-right: 2px; }
.mb-tab.compact { padding: 0; }
.mb-tab.stacked { box-shadow: inset 0 -2px @mb_accent; margin-right: 0; }
.mb-tab.stacked.gend { margin-right: 4px; }
.mb-tab.stacked.compact { border-radius: 6px 6px 0 0; }
.mb-tab.insplit { box-shadow: inset 0 0 0 1px @mb_accent; }
.mb-tab.stacked.insplit { box-shadow: inset 0 0 0 1px @mb_accent, inset 0 -2px @mb_accent; }
.mb-tab.mb-dropbefore { box-shadow: inset 3px 0 @mb_accent; }
.mb-tab.mb-dropafter { box-shadow: inset -3px 0 @mb_accent; }
.mb-tab.mb-stackdrop { box-shadow: inset 0 0 0 2px @mb_accent; background: alpha(@mb_accent, 0.25); }
.mb-col.mb-col-active { box-shadow: inset 0 2px @mb_accent; padding-top: 2px; }
.mb-dropzone { background: alpha(@mb_accent, 0.06); }
.mb-dropzone > box { margin: 10px; border-radius: 12px; border: 2px dashed alpha(@mb_accent, 0.0); }
.mb-dropzone > box.mb-hot { border-color: @mb_accent; background: alpha(@mb_accent, 0.22); }
.mb-dropzone label { font-size: 1.15em; font-weight: bold; opacity: 0; color: #ffffff; text-shadow: 0 1px 4px rgba(0,0,0,0.9); }
.mb-dropzone > box.mb-hot label { opacity: 1; }
.mb-tl { min-width: 460px; }
.mb-tl .mb-tl-head { font-weight: bold; padding: 6px 8px 2px 8px; }
.mb-tl .mb-tl-sub { padding-left: 18px; }
.mb-tl .mb-tl-row { padding: 4px 8px; }
.mb-tl .mb-tl-row.mb-on { background: alpha(@mb_accent, 0.18); }
.mb-tl .mb-dim { opacity: 0.6; font-size: 0.9em; }
.mb-tl .mb-tl-win { opacity: 0.6; font-size: 0.85em; }
.mb-tab label { font-size: 0.93em; }
.mb-tab.private label { color: #b48cff; }
.mb-tab.loading:not(.active) { box-shadow: inset 0 -2px @mb_accent; }
.mb-private-win .mb-titlebar { background-image: linear-gradient(rgba(140, 80, 220, 0.22), rgba(140, 80, 220, 0.22)); }
.mb-x { min-width: 22px; min-height: 22px; padding: 0; margin: 0; border-radius: 99px; }
.mb-plus { min-width: 28px; min-height: 28px; padding: 0; margin: 3px 4px; border-radius: 99px; }
.mb-toolbar { padding: 5px 6px; }
.mb-toolbar > button { padding: 6px; min-width: 24px; min-height: 24px; border-radius: 99px; }
.mb-toolbar > button.mb-on { color: @mb_accent; }
.mb-busy { color: @mb_accent; }
.mb-url { border-radius: 99px; min-height: 34px; padding: 0 14px; margin: 0 4px; }
.mb-url-entry, .mb-url-entry:focus, .mb-url-entry:focus-within { background: none; border: none; box-shadow: none; outline: none; min-height: 32px; padding: 0; }
.mb-url .mb-ico { opacity: 0.75; }
.mb-logo { padding: 4px 8px; margin: 0 2px 0 2px; border-radius: 8px; }
.mb-win { min-width: 40px; min-height: 30px; padding: 0; border-radius: 0; margin-top: -4px; }
.mb-winclose:hover { background: #c42b1c; color: #ffffff; }
.mb-titlebar { padding-right: 0; }
.mb-avatar { font-weight: bold; }
.mb-hover { padding: 3px 9px; border-radius: 0 7px 0 0; font-size: 0.9em; }
.mb-find { padding: 6px; margin: 8px 16px; border-radius: 12px; box-shadow: 0 3px 12px rgba(0,0,0,0.35); }
.mb-sug row { padding: 7px 12px; border-radius: 8px; }
.mb-sug .mb-dim { opacity: 0.6; font-size: 0.92em; }
.mb-progress, .mb-progress trough, .mb-progress progress { min-height: 2px; }
.mb-progress trough { background: transparent; }
.mb-status { padding: 0 8px; min-height: 30px; font-size: 0.88em; }
.mb-lock { background: linear-gradient(to bottom, #3c3c42, #26262b); color: #f2f2f4; }
.mb-lockbtn { min-width: 160px; min-height: 160px; border-radius: 40px; background: rgba(255,255,255,0.08); color: #f2f2f4; border: none; box-shadow: none; }
.mb-lockbtn:hover { background: rgba(255,255,255,0.14); }
.mb-lock entry { background: rgba(255,255,255,0.1); color: #f2f2f4; border-radius: 10px; min-height: 34px; }
.mb-lockmsg { color: #ff8a8a; min-height: 1.3em; }
.mb-status button { padding: 0 6px; min-height: 24px; min-width: 24px; }
.mb-status scale { padding: 0; margin: 0; }
.mb-status scale trough { min-height: 3px; }
.mb-status scale slider { min-width: 10px; min-height: 10px; margin: -4px; }
.mb-status .mb-stsep { margin: 7px 0; }
.mb-status .mb-pill { border-radius: 99px; border: 1px solid @mb_accent; color: @mb_accent; }
.mb-status .mb-home { border-radius: 9px; padding: 0 9px; font-size: 0.92em; font-weight: 600; border: 1px solid alpha(currentColor, 0.3); }
.mb-status .mb-home.on { background: #f5a524; color: #1b1200; border-color: #f5a524; }
.mb-inurl { min-width: 24px; min-height: 24px; padding: 2px; border-radius: 99px; }
.mb-inurl.mb-on { color: @mb_accent; }
.mb-url .mb-ico.mb-secure { color: #3fb950; opacity: 1; }
.mb-eng { min-width: 22px; min-height: 22px; padding: 0; border-radius: 6px; font-weight: bold; font-size: 0.85em; background: alpha(@mb_accent, 0.18); color: @mb_accent; }
.mb-eng.mb-eng-pic { background: transparent; }
.mb-eng.mb-eng-pic:hover { background: alpha(@mb_accent, 0.12); }
.mb-siteinfo .heading { font-weight: bold; font-size: 1.05em; }
.mb-dlpanel .heading { font-weight: bold; font-size: 1.1em; }
.mb-dlrow { padding: 6px 8px; border-radius: 8px; }
.mb-dlrow:hover { background: alpha(currentColor, 0.07); }
.mb-dlfile { min-width: 26px; min-height: 30px; border: 1.5px solid alpha(currentColor, 0.5); border-radius: 4px; font-size: 7pt; font-weight: bold; opacity: 0.75; }
.mb-dllink { padding: 0 2px; min-height: 0; color: @mb_accent; }
.mb-dlpanel progressbar trough, .mb-dlpanel progressbar progress { min-height: 3px; }
.mb-dlring, .mb-fx { color: @mb_accent; }
.mb-urlprog { margin: 0 4px; color: alpha(@mb_accent, 0.25); }
.mb-menu button { padding: 6px 14px; }
.mb-update { padding: 6px 12px; border-bottom: 1px solid alpha(currentColor, 0.15); }
"#;

/// The loading fill in the address bar: follows the pill's rounded left end, flat leading edge.
/// The fraction is the widget name; the colour comes from CSS (`.mb-urlprog { color }`).
fn draw_url_progress(a: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: i32, h: i32) {
    let frac: f64 = a.widget_name().parse().unwrap_or(0.0);
    let (w, h) = (w as f64, h as f64);
    let r = h / 2.0;
    // clip to the address bar's pill shape, then fill up to the fraction
    cr.new_sub_path();
    cr.arc(r, r, r, std::f64::consts::FRAC_PI_2, 3.0 * std::f64::consts::FRAC_PI_2);
    cr.arc(w - r, r, r, -std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2);
    cr.close_path();
    cr.clip();
    let c = a.color();
    cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
    cr.rectangle(0.0, 0.0, w * frac.clamp(0.0, 1.0), h);
    let _ = cr.fill();
}

fn dl_ring(ui: &Ui) -> Option<gtk::DrawingArea> {
    ui.dl.child()?.downcast::<gtk::Overlay>().ok()?.last_child()?.downcast::<gtk::DrawingArea>().ok()
}

/// The ring round the downloads button: the share received, or a turning arc when the size is unknown.
fn draw_dl_ring(a: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: i32, h: i32) {
    let name = a.widget_name();
    let c = a.color();
    let (cx, cy, r) = (w as f64 / 2.0, h as f64 / 2.0, (w.min(h) as f64) / 2.0 - 1.5);
    let top = -std::f64::consts::FRAC_PI_2;
    cr.set_line_width(2.0);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, 0.25);
    cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
    let _ = cr.stroke();
    cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
    if name == "indet" {
        let t = (now_ms() % 1000) as f64 / 1000.0 * std::f64::consts::TAU;
        cr.arc(cx, cy, r, top + t, top + t + 1.6);
    } else {
        let f: f64 = name.parse().unwrap_or(0.0);
        if f <= 0.0 {
            return;
        }
        cr.arc(cx, cy, r, top, top + f.max(0.02) * std::f64::consts::TAU);
    }
    let _ = cr.stroke();
}

/// A download started: a dot flies from where the mouse was on the page to the downloads button.
fn whoosh(b: &B) {
    let (ui, ptr) = {
        let br = b.borrow();
        (br.ui.clone(), br.x.last_ptr.filter(|p| p.0 == br.cur).map(|p| (p.1, p.2)))
    };
    let Some(top) = ui.win.child() else { return };
    let Some(fx) = top.last_child().and_then(|w| w.downcast::<gtk::DrawingArea>().ok()) else { return };
    if !ui.dl.is_visible() || !ui.toolbar.is_visible() {
        return;
    }
    let Some(end) = ui.dl.compute_point(&top, &gtk::graphene::Point::new(ui.dl.width() as f32 / 2.0, ui.dl.height() as f32 / 2.0)) else { return };
    let start = match ptr {
        Some(p) => p,
        None => {
            let c = ui.over.compute_point(&top, &gtk::graphene::Point::new(ui.over.width() as f32 / 2.0, ui.over.height() as f32 / 2.0));
            c.map(|p| (p.x() as f64, p.y() as f64)).unwrap_or((400.0, 400.0))
        }
    };
    let (ex, ey) = (end.x() as f64, end.y() as f64);
    let t0 = now_ms();
    let dur = 650.0;
    fx.set_visible(true);
    fx.set_draw_func(move |a, cr, _, _| {
        let t = ((now_ms() - t0) as f64 / dur).min(1.0);
        let c = a.color();
        let (sx, sy) = start;
        // a curve that rises first, then drops into the button
        let (qx, qy) = ((sx + ex) / 2.0, sy.min(ey) - 120.0);
        let at = |t: f64| {
            let u = 1.0 - t;
            (u * u * sx + 2.0 * u * t * qx + t * t * ex, u * u * sy + 2.0 * u * t * qy + t * t * ey)
        };
        let e = 1.0 - (1.0 - t).powi(3);
        for k in 0..10 {
            let tk = (e - k as f64 * 0.035).max(0.0);
            let (x, y) = at(tk);
            let alpha = (1.0 - k as f64 / 10.0) * if t > 0.85 { (1.0 - t) / 0.15 } else { 1.0 };
            cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, alpha * 0.9);
            cr.arc(x, y, 7.0 - k as f64 * 0.55, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
    });
    fx.add_tick_callback(move |w, _| {
        w.queue_draw();
        if now_ms() - t0 > dur as u64 + 30 {
            w.set_visible(false);
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

fn system_css() -> String {
    format!(
        "@define-color mb_accent @theme_selected_bg_color;
{BASE_CSS}
.mb-titlebar {{ background: shade(@theme_bg_color, 0.9); }}
.mb-tab, .mb-tlbtn {{ color: alpha(@theme_fg_color, 0.75); }}
.mb-tlbtn:hover {{ color: @theme_fg_color; }}
.mb-tab:hover {{ background: alpha(@theme_fg_color, 0.06); }}
.mb-tab.active {{ background: @theme_bg_color; color: @theme_fg_color; }}
.mb-toolbar {{ background: @theme_bg_color; border-bottom: 1px solid alpha(@theme_fg_color, 0.12); }}
.mb-url {{ background: @theme_base_color; border: 1px solid alpha(@theme_fg_color, 0.15); }}
.mb-url:focus-within {{ border-color: @theme_selected_bg_color; }}
.mb-status {{ background: @theme_bg_color; color: alpha(@theme_fg_color, 0.7); border-top: 1px solid alpha(@theme_fg_color, 0.12); }}
.mb-hover {{ background: @theme_bg_color; color: @theme_fg_color; border: 1px solid alpha(@theme_fg_color, 0.15); }}
.mb-find {{ background: @theme_bg_color; }}
"
    )
}

fn themed_css(t: &Value) -> String {
    let c = |k: &str| t[k].as_str().unwrap_or("#888888").to_string();
    let (bg, tab, active, fg, muted, line, accent) = (c("bg"), c("tab"), c("active"), c("fg"), c("muted"), c("line"), c("accent"));
    format!(
        "@define-color mb_accent {accent};
{BASE_CSS}
.mb-titlebar {{ background: {bg}; color: {fg}; }}
.mb-tab {{ color: {muted}; }}
.mb-tab:hover {{ background: alpha({fg}, 0.06); }}
.mb-tab.active {{ background: {active}; color: {fg}; }}
.mb-plus, .mb-win, .mb-tab button {{ color: {fg}; }}
.mb-titlebar .mb-tlbtn {{ color: {muted}; }}
.mb-titlebar .mb-tlbtn:hover {{ color: {fg}; background: alpha({fg}, 0.08); }}
.mb-toolbar {{ background: {active}; color: {fg}; border-bottom: 1px solid {line}; }}
.mb-toolbar > button {{ color: {fg}; }}
.mb-toolbar > button:disabled {{ color: alpha({fg}, 0.35); }}
.mb-url {{ background: {tab}; color: {fg}; border: 1px solid {line}; box-shadow: none; outline: none; }}
.mb-url:focus-within {{ border-color: {accent}; }}
.mb-url .mb-ico {{ color: {muted}; }}
.mb-url-entry {{ color: {fg}; }}
.mb-status {{ background: {active}; color: {muted}; border-top: 1px solid {line}; }}
.mb-status button {{ color: {muted}; }}
.mb-hover {{ background: {active}; color: {fg}; border: 1px solid {line}; }}
.mb-find {{ background: {active}; color: {fg}; }}
.mb-content {{ background: {bg}; }}
"
    )
}

fn apply_theme(b: &B) {
    let (ui, css, dark, key) = {
        let br = b.borrow();
        let id = s_str(&br.settings, "appearance.themeId");
        let system = id.is_empty() || id == "system";
        let t = theme_vars(&br);
        let css = if system { system_css() } else { themed_css(&t) };
        let key = css.clone();
        if key == br.css_key {
            return;
        }
        (br.css.clone(), css, if system { None } else { Some(t["dark"].as_bool().unwrap_or(true)) }, key)
    };
    b.borrow_mut().css_key = key;
    ui.load_from_string(&css);
    if let (Some(d), Some(s)) = (dark, gtk::Settings::default()) {
        s.set_gtk_application_prefer_dark_theme(d);
    }
}

// ---------------------------------------------------------------- refreshing the native interface

pub fn push(b: &B) {
    if b.borrow().push_pending {
        return;
    }
    b.borrow_mut().push_pending = true;
    let b = b.clone();
    glib::timeout_add_local_once(Duration::from_millis(30), move || {
        b.borrow_mut().push_pending = false;
        refresh(&b);
    });
}

/// Open my:// pages (start page, settings, ...) pick up theme and wallpaper changes without a refresh, as in Electron.
pub fn notify_pages(b: &B, p: &str) {
    if !p.is_empty() && !(p.starts_with("appearance") || p.starts_with("startPage.wallpaper") || p == "startPage") {
        return;
    }
    thread_local! { static GEN: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
    let g = GEN.with(|c| { c.set(c.get() + 1); c.get() });
    let b = b.clone();
    let p = p.to_string();
    glib::timeout_add_local_once(Duration::from_millis(150), move || {
        if GEN.with(|c| c.get()) != g {
            return;
        }
        let views: Vec<WebView> = b.borrow().tabs.iter().filter(|t| t.url.starts_with("my:")).map(|t| t.view.clone()).collect();
        for v in views {
            emit(&v, "settings:changed", json!([p]));
        }
    });
}

/// Send an event to one of the internal pages.
pub fn emit(v: &WebView, ch: &str, args: Value) {
    v.run_js(&format!("window.__emit&&window.__emit({},{});", json!(ch), args));
}

fn display_url(u: &str) -> String {
    if u.starts_with("my://start") || u == "about:blank" {
        String::new()
    } else {
        u.to_string()
    }
}

fn set_url_text(b: &B, ui: &Ui, text: &str) {
    if ui.url.text() == text {
        return;
    }
    b.borrow_mut().url_guard = true;
    ui.url.set_text(text);
    b.borrow_mut().url_guard = false;
}

// ---------------------------------------------------------------- windows

fn win_ui(br: &Br, wid: u32) -> Option<Rc<Ui>> {
    br.wins.iter().find(|w| w.id == wid).map(|w| w.ui.clone())
}

fn tab_win(br: &Br, tid: u32) -> Option<u32> {
    br.tabs.iter().find(|t| t.id == tid).map(|t| t.win)
}

/// The window a tab is in.
fn tab_ui(b: &B, tid: u32) -> Option<Rc<Ui>> {
    let br = b.borrow();
    tab_win(&br, tid).and_then(|w| win_ui(&br, w))
}

fn set_win_active(br: &mut Br, wid: u32, tid: u32) {
    if let Some(w) = br.wins.iter_mut().find(|w| w.id == wid) {
        w.active = tid;
    }
    if br.cur == wid {
        br.active = tid;
    }
}

/// Make `wid` the window the menus, shortcuts and address-bar logic act on.
fn set_cur(b: &B, wid: u32) {
    let mut br = b.borrow_mut();
    if br.cur == wid {
        return;
    }
    let Some((ui, act)) = br.wins.iter().find(|w| w.id == wid).map(|w| (w.ui.clone(), w.active)) else { return };
    br.cur = wid;
    br.ui = ui;
    br.active = act;
    br.suggest.clear();
    br.sel = -1;
    br.url_dirty = false;
}

/// Open a new window (empty: the caller adds tabs). Returns its id.
fn new_window(b: &B, private: bool) -> u32 {
    let (root, wid) = {
        let mut br = b.borrow_mut();
        let wid = br.next_win;
        br.next_win += 1;
        (br.root.clone(), wid)
    };
    let ui = Rc::new(build_ui(&root));
    if private {
        ui.win.add_css_class("mb-private-win");
    }
    b.borrow_mut().wins.push(Win { id: wid, ui: ui.clone(), active: 0, strip_order: vec![], tool_key: String::new(), private, split: vec![], split_root: None, split_cols: vec![] });
    wire_ui(b, wid);
    ui.win.present();
    set_cur(b, wid);
    lock::window_opened(b, wid);
    push(b);
    wid
}

/// A window was closed: drop its tabs. The last window closing quits the browser.
fn window_closed(b: &B, wid: u32) {
    let last = b.borrow().wins.len() <= 1;
    if last {
        save_all(&b.borrow());
        quit();
        return;
    }
    let views: Vec<WebView> = {
        let mut br = b.borrow_mut();
        let gone: Vec<Tab> = {
            let (keep, gone): (Vec<Tab>, Vec<Tab>) = std::mem::take(&mut br.tabs).into_iter().partition(|t| t.win != wid);
            br.tabs = keep;
            gone
        };
        for t in &gone {
            if is_web(&t.url) && !t.private {
                let (u, ti) = (t.url.clone(), t.title.clone());
                remember_closed(&mut br, &u, &ti);
            }
        }
        br.wins.retain(|w| w.id != wid);
        gone.into_iter().map(|t| t.view).collect()
    };
    for v in views {
        v.try_close();
    }
    let other = b.borrow().wins.first().map(|w| w.id);
    if b.borrow().cur == wid {
        if let Some(o) = other {
            // force the switch even though `cur` still names the closed window
            b.borrow_mut().cur = 0;
            set_cur(b, o);
        }
    }
    push(b);
    schedule_save(b);
}

/// Move a tab to another window (or a new one when `to` is None), optionally next to another tab there.
fn move_to_window(b: &B, tid: u32, to: Option<u32>, near: Option<(u32, bool)>) {
    let Some(src) = tab_win(&b.borrow(), tid) else { return };
    let dst = match to {
        Some(w) => w,
        None => {
            // a window's only tab stays where it is
            if b.borrow().tabs.iter().filter(|t| t.win == src).count() < 2 {
                return;
            }
            let private = b.borrow().tabs.iter().find(|t| t.id == tid).is_some_and(|t| t.private);
            new_window(b, private)
        }
    };
    if dst == src {
        if let Some((target, after)) = near {
            move_tab(b, tid, target, after);
        }
        return;
    }
    split::remove(b, tid);
    let (src_ui, dst_ui, view, root, was_active, src_left) = {
        let mut br = b.borrow_mut();
        let Some(pos) = br.tabs.iter().position(|t| t.id == tid) else { return };
        let mut t = br.tabs.remove(pos);
        t.win = dst;
        t.opener = None;
        t.group = None;
        let (view, root) = (t.view.clone(), t.w.root.clone());
        let at = match near {
            Some((target, after)) => br.tabs.iter().position(|x| x.id == target).map(|i| if after { i + 1 } else { i }).unwrap_or(br.tabs.len()),
            None => br.tabs.len(),
        };
        br.tabs.insert(at, t);
        extra::prune_stacks(&mut br);
        let was_active = br.wins.iter().any(|w| w.id == src && w.active == tid);
        let src_left: Vec<u32> = br.tabs.iter().filter(|t| t.win == src).map(|t| t.id).collect();
        (win_ui(&br, src), win_ui(&br, dst), view, root, was_active, src_left)
    };
    let (Some(src_ui), Some(dst_ui)) = (src_ui, dst_ui) else { return };
    if let Some(p) = root.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) {
        p.remove(&root);
    }
    src_ui.stack.remove(&view);
    dst_ui.stack.add_named(&view, Some(&tid.to_string()));
    if src_left.is_empty() {
        src_ui.win.close();
    } else if was_active {
        switch_tab(b, src_left[0]);
    }
    switch_tab(b, tid);
    dst_ui.win.present();
    push(b);
    schedule_save(b);
}

fn refresh(b: &B) {
    apply_theme(b);
    let ids: Vec<u32> = b.borrow().wins.iter().map(|w| w.id).collect();
    for wid in ids {
        refresh_win(b, wid);
    }
}

fn refresh_win(b: &B, wid: u32) {
    struct Snap {
        w: TabW,
        title: String,
        tip: String,
        loading: bool,
        pinned: bool,
        private: bool,
        muted: bool,
        audio: bool,
        active: bool,
        fav: Option<gdk::Texture>,
        stacked: bool,
        gend: bool,
        insplit: bool,
    }
    build_toolbar(b, wid);
    let Some((ui, snaps, order, reorder, act, is_cur, private_win)) = ({
        let br = b.borrow();
        br.wins.iter().find(|w| w.id == wid).map(|win| {
            let mine: Vec<&Tab> = br.tabs.iter().filter(|t| t.win == wid).collect();
            let snaps: Vec<Snap> = mine
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let title = t.custom.clone().unwrap_or_else(|| if t.title.is_empty() { if t.url.starts_with("my://start") { "New Tab".to_string() } else { t.url.clone() } } else { t.title.clone() });
                    Snap {
                        w: t.w.clone(),
                        tip: format!("{title}\n{}", t.pending.as_deref().unwrap_or(&t.url)),
                        title,
                        loading: t.loading,
                        pinned: t.pinned,
                        private: t.private,
                        muted: t.muted,
                        audio: t.view.is_playing_audio(),
                        active: t.id == win.active,
                        fav: if is_web(&t.url) { t.view.favicon() } else { None },
                        stacked: t.group.is_some(),
                        gend: t.group.is_some() && mine.get(i + 1).map_or(true, |n| n.group != t.group),
                        insplit: win.split.contains(&t.id),
                    }
                })
                .collect();
            let order: Vec<u32> = br.tabs.iter().filter(|t| t.win == wid).map(|t| t.id).collect();
            let reorder = order != win.strip_order;
            let act = br.tabs.iter().find(|t| t.id == win.active).map(|t| {
                let bookmarked = br.bookmarks.iter().any(|x| x["url"].as_str() == Some(t.url.as_str()) && data::live(x));
                let back = t.view.can_go_back() || t.opener.is_some_and(|o| br.tabs.iter().any(|x| x.id == o && x.win == wid));
                (t.view.clone(), t.url.clone(), t.title.clone(), t.loading, t.progress, t.hover.clone(), t.readable, t.reader_on, bookmarked, t.private, back)
            });
            (win.ui.clone(), snaps, order, reorder, act, br.cur == wid, win.private)
        })
    }) else {
        return;
    };

    // tab strip
    if reorder {
        while let Some(c) = ui.strip.first_child() {
            ui.strip.remove(&c);
        }
        for s in &snaps {
            // a tab that came from another window is still in that window's strip
            if let Some(p) = s.w.root.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) {
                p.remove(&s.w.root);
            }
            ui.strip.append(&s.w.root);
        }
        ui.strip.append(&ui.plus);
        if let Some(w) = b.borrow_mut().wins.iter_mut().find(|w| w.id == wid) {
            w.strip_order = order;
        }
    }
    // the room left beside the logo, the drag space and the window buttons
    let avail = (ui.win.width() - 280).max(200);
    // pinned tabs and the tabs of a stack you are not on are small icon tabs
    let compact = |s: &Snap| s.pinned || (s.stacked && !s.active);
    let small = snaps.iter().filter(|s| compact(s)).count() as i32;
    let n = (snaps.len() as i32 - small).max(1);
    let tw = ((avail - 44 - small * 46) / n).clamp(100, 240);
    for s in &snaps {
        let w = &s.w;
        let small = compact(s);
        // only touch what changed: setting every tab's tooltip on every refresh took ~10 ms with 60 tabs, and
        // refreshes run up to ~30 times a second while a page loads
        let width = if small { 44 } else { tw };
        if w.root.size_request().0 != width {
            w.root.set_size_request(width, -1);
        }
        if w.label.text() != s.title {
            w.label.set_text(&s.title);
        }
        if w.root.tooltip_text().as_deref() != Some(s.tip.as_str()) {
            w.root.set_tooltip_text(Some(&s.tip));
        }
        for (cls, on) in [
            ("active", s.active),
            ("pinned", s.pinned),
            ("compact", small),
            ("stacked", s.stacked),
            ("gend", s.gend),
            ("insplit", s.insplit),
            ("private", s.private),
            ("loading", s.loading),
        ] {
            if on {
                w.root.add_css_class(cls);
            } else {
                w.root.remove_css_class(cls);
            }
        }
        w.spin.set_visible(s.loading);
        w.spin.set_spinning(s.loading);
        match &s.fav {
            Some(t) => {
                if w.icon.paintable().as_ref() != Some(t.upcast_ref::<gdk::Paintable>()) {
                    w.icon.set_paintable(Some(t));
                }
                w.icon.set_visible(!s.loading);
                w.glyph.set_visible(false);
            }
            None => {
                icons::set(&w.glyph, if s.private { "private" } else { "globe" });
                w.glyph.set_visible(!s.loading);
                w.icon.set_visible(false);
            }
        }
        w.label.set_visible(!small);
        w.close.set_visible(!small);
        // a small tab centres its icon
        for ic in [w.icon.upcast_ref::<gtk::Widget>(), w.glyph.upcast_ref(), w.spin.upcast_ref()] {
            ic.set_hexpand(small);
            ic.set_halign(gtk::Align::Center);
        }
        w.audio.set_visible((s.audio || s.muted) && !small);
        icons::set(&w.audio, if s.muted { "muted" } else { "volume" });
    }

    // toolbar
    let settings = b.borrow().settings.clone();
    let Some((view, url, title, loading, progress, hover, _readable, reader_on, bookmarked, private, back)) = act else { return };
    ui.back.set_sensitive(back);
    ui.fwd.set_sensitive(view.can_go_forward());
    icons::set(&ui.reload, if loading { "stop" } else { "reload" });
    ui.reload.set_tooltip_text(Some(if loading { "Stop (Esc)" } else { "Reload (Ctrl+R)" }));
    let (editing, focus) = {
        let br = b.borrow();
        (br.url_dirty, br.url_focus)
    };
    if !(is_cur && editing && focus) {
        set_url_text(b, &ui, &display_url(&url));
    }
    let (icon, tip) = if url.starts_with("https://") {
        ("lock", "Connection is secure")
    } else if url.starts_with("http://") {
        ("warn", "Not secure: this page does not use HTTPS")
    } else if private {
        ("private", "Private tab")
    } else if is_cur && focus {
        // the magnifier only while typing a search, as in the Electron build
        ("search", "Search or enter address")
    } else {
        ("info", "Page information")
    };
    icons::set(&ui.sec, icon);
    if icon == "lock" {
        ui.sec.add_css_class("mb-secure");
    } else {
        ui.sec.remove_css_class("mb-secure");
    }
    {
        let br = b.borrow();
        let mut st = br.settings.clone();
        if let Some(t) = &br.x.engine_temp {
            st["search"]["default"] = json!(t);
        }
        let e = engine(&st, None);
        let name = e["name"].as_str().unwrap_or("?").to_string();
        let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
        let host = favicons::host_for(e["url"].as_str().unwrap_or(""));
        drop(br);
        // the engine's own icon once we have it, its first letter until then
        let want = format!("icon:{host}");
        match favicons::image(b, &host, 16) {
            Some(img) if ui.eng.widget_name() != want.as_str() => {
                ui.eng.set_child(Some(&img));
                ui.eng.set_widget_name(&want);
                ui.eng.add_css_class("mb-eng-pic");
            }
            Some(_) => {}
            None if ui.eng.label().as_deref() != Some(letter.as_str()) => {
                ui.eng.set_label(&letter);
                ui.eng.set_widget_name("");
                ui.eng.remove_css_class("mb-eng-pic");
            }
            None => {}
        }
        ui.eng.set_tooltip_text(Some(&format!("Searching with {name} (click to change)")));
    }
    ui.sec.set_tooltip_text(Some(tip));
    icons::set(&ui.star, if bookmarked { "star-on" } else { "star" });
    ui.star.set_sensitive(is_web(&url));
    if bookmarked {
        ui.star.add_css_class("mb-on");
    } else {
        ui.star.remove_css_class("mb-on");
    }
    // always there on web pages (not only when the page looks like an article); the toolbar setting can still hide it
    ui.reader.set_visible(is_web(&url) && s_bool(&settings, "appearance.toolbar.reader", true));
    if let Some(k) = named_button(ui.urlbox.upcast_ref(), "url-key") {
        pwui::update_key(b, &k, &view);
    }
    if reader_on {
        ui.reader.add_css_class("mb-on");
    } else {
        ui.reader.remove_css_class("mb-on");
    }
    let shield = s_bool(&settings, "privacy.blockTrackers", true);
    let site = extra::site_key(&view.uri().map(|s| s.to_string()).unwrap_or_default());
    let site_allowed = !site.is_empty() && extra::site_allowed(&settings, &site);
    icons::set(&ui.shield, if shield && !site_allowed { "shield-on" } else { "shield-off" });
    let tip = if !shield {
        "Tracker blocker is off everywhere (click to turn it on)".to_string()
    } else if site_allowed {
        format!("Tracker blocker and cookie pop-up hiding are off for {site} (click to turn them back on)")
    } else if site.is_empty() {
        "Tracker blocker is on".to_string()
    } else {
        format!("Tracker blocker and cookie pop-up hiding are on (click to turn them off for {site})")
    };
    ui.shield.set_tooltip_text(Some(&tip));
    let (busy, total) = {
        let br = b.borrow();
        (br.downloads.iter().filter(|d| d["state"] == "progressing").count(), br.downloads.len())
    };
    // the downloads button only shows once something was downloaded (until the list is cleared)
    ui.dl.set_visible(total > 0);
    let ring = {
        let br = b.borrow();
        let (rec, tot, unknown) = br.downloads.iter().filter(|d| d["state"] == "progressing").fold((0f64, 0f64, false), |(r, t, u), d| {
            let tt = d["total"].as_f64().unwrap_or(0.0);
            (r + d["received"].as_f64().unwrap_or(0.0), t + tt, u || tt <= 0.0)
        });
        if busy == 0 { String::new() } else if unknown || tot <= 0.0 { "indet".to_string() } else { format!("{:.3}", (rec / tot).clamp(0.0, 1.0)) }
    };
    if let Some(r) = dl_ring(&ui) {
        if r.widget_name() != ring {
            r.set_widget_name(&ring);
            r.queue_draw();
        }
        r.set_visible(!ring.is_empty());
    }
    if busy > 0 {
        ui.dl.add_css_class("mb-busy");
        ui.dl.set_tooltip_text(Some(&format!("Downloads: {busy} in progress")));
    } else {
        ui.dl.remove_css_class("mb-busy");
        ui.dl.set_tooltip_text(Some(&format!("Downloads ({total})")));
    }
    let suffix = if private_win { "mbrowser (Private)" } else { "mbrowser" };
    ui.win.set_title(Some(&if title.is_empty() { suffix.to_string() } else { format!("{title} – {suffix}") }));
    let gest = b.borrow().gest.as_ref().filter(|g| !g.5.is_empty()).map(|g| format!("Gesture: {}", g.5.replace('L', "←").replace('R', "→").replace('U', "↑").replace('D', "↓")));
    let hover = if is_cur { gest.unwrap_or(hover) } else { hover };
    let status_on = s_bool(&settings, "appearance.statusBar", true) && !ui.win.is_fullscreen();
    ui.status.set_visible(status_on);
    if status_on {
        // the link under the mouse goes in the status bar instead of floating over the page
        ui.hover.set_visible(false);
        let text = if !hover.is_empty() { hover.clone() } else if loading { "Loading…".to_string() } else { String::new() };
        ui.st_text.set_text(&text);
        ui.st_dl.set_visible(busy > 0);
        ui.st_dl.set_label(&format!("⬇ {busy} downloading"));
        let pct = (view.zoom_level() * 100.0).round();
        ui.st_pct.set_label(&format!("{pct}%"));
        if (ui.st_zoom.value() - pct).abs() > 0.5 {
            b.borrow_mut().x.st_guard = true;
            ui.st_zoom.set_value(pct);
            b.borrow_mut().x.st_guard = false;
        }
        ui.st_dash.set_visible(!dashboard_url(b).is_empty());
        let (h_avail, h_on) = homenet::chip(b);
        ui.st_home.set_visible(h_avail);
        if h_on { ui.st_home.add_css_class("on") } else { ui.st_home.remove_css_class("on") }
        ui.st_home.set_label(if h_on { "Home network" } else { "Home network: off" });
        ui.st_home.set_tooltip_text(Some(if h_on { "Home network mode is ON: addresses like 192.168.1.1 open on your HOME network, not this computer\u{2019}s. Click to turn off." } else { "Turn on home network mode" }));
        let n = snaps.len();
        ui.st_tabs.set_text(&format!("{n} {}", if n == 1 { "tab" } else { "tabs" }));
    } else {
        ui.hover.set_text(&hover);
        ui.hover.set_visible(!hover.is_empty());
    }
    let busy = loading && progress < 1.0;
    // in the address bar when it is shown, else the thin line over the page
    let in_bar = ui.urlwrap.is_visible() && ui.urlwrap.parent().is_some() && ui.toolbar.is_visible();
    ui.url_prog.set_visible(busy && in_bar);
    let f = format!("{:.3}", progress.max(0.08));
    if ui.url_prog.widget_name() != f {
        ui.url_prog.set_widget_name(&f);
        ui.url_prog.queue_draw();
    }
    ui.progress.set_visible(busy && !in_bar);
    ui.progress.set_fraction(progress.max(0.08));
}

/// Put the toolbar buttons in the order the settings ask for.
fn build_toolbar(b: &B, wid: u32) {
    let Some((ui, order, key, prof, logo)) = ({
        let br = b.borrow();
        let tb = &br.settings["appearance"]["toolbar"];
        let mut order: Vec<String> = tb["order"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
        if order.is_empty() {
            order = ["back", "forward", "reload", "address", "shield", "downloads", "star", "profile"].iter().map(|s| s.to_string()).collect();
        }
        if !order.iter().any(|x| x == "address") {
            order.push("address".into());
        }
        let shown: Vec<String> = order.into_iter().filter(|k| k == "address" || tb[k.as_str()].as_bool().unwrap_or(k == "home")).collect();
        let prof = br.prof_name.clone();
        // the menu logo follows the program icon setting (appearance.icon, white "m" by default)
        let kind = s_str(&br.settings, "appearance.icon");
        let kind = if kind.is_empty() { "white-m".to_string() } else { kind };
        let logo = match kind.as_str() {
            "color" | "blue" | "white" | "blue-m" | "white-m" => br.root.join(format!("assets/icons/{kind}.png")),
            _ => br.root.join("assets/icon.png"),
        };
        let key = format!("{}|{}|{}|{}|{}", shown.join(","), prof, kind, br.prof_av.0, br.prof_av.1.len() ^ br.prof_av.1.chars().rev().take(64).map(|c| c as usize).sum::<usize>());
        br.wins.iter().find(|w| w.id == wid).filter(|w| w.tool_key != key).map(|w| (w.ui.clone(), shown, key, prof, logo))
    }) else {
        return;
    };
    let (ui, order, key, prof, logo) = (ui, order, key, prof, logo);
    if let Some(img) = ui.menu.child().and_then(|c| c.downcast::<gtk::Image>().ok()) {
        img.set_from_file(Some(&logo));
    }
    if let Some(w) = b.borrow_mut().wins.iter_mut().find(|w| w.id == wid) {
        w.tool_key = key;
    }
    while let Some(c) = ui.toolbar.first_child() {
        ui.toolbar.remove(&c);
    }
    for k in &order {
        let w: Option<gtk::Widget> = match k.as_str() {
            "back" => Some(ui.back.clone().upcast()),
            "forward" => Some(ui.fwd.clone().upcast()),
            "reload" => Some(ui.reload.clone().upcast()),
            "home" => Some(ui.home.clone().upcast()),
            "address" => Some(ui.urlwrap.clone().upcast()),
            "shield" => Some(ui.shield.clone().upcast()),
            "downloads" => Some(ui.dl.clone().upcast()),
            "star" => Some(ui.star.clone().upcast()),
            "profile" => Some(ui.profile.clone().upcast()),
            _ => None,
        };
        if let Some(w) = w {
            ui.toolbar.append(&w);

        }
    }
    let name = if prof.is_empty() { "Default" } else { prof.as_str() };
    let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "D".into());
    let _ = initial;
    let (pcolor, pavatar) = b.borrow().prof_av.clone();
    ui.profile.set_child(Some(&avatar_chip(&pcolor, &pavatar, name, 26)));
    ui.profile.set_tooltip_text(Some(&format!("Profile: {name}")));
}

// ---------------------------------------------------------------- tabs

fn new_tab_url(br: &Br) -> String {
    match s_str(&br.settings, "general.newTab").as_str() {
        "blank" => "about:blank".into(),
        "home" => s_str(&br.settings, "general.homepage"),
        _ => "my://start".into(),
    }
}

fn active_view(b: &B) -> Option<WebView> {
    let br = b.borrow();
    br.tabs.iter().find(|t| t.id == br.active).map(|t| t.view.clone())
}

fn tab_view(b: &B, id: u32) -> Option<WebView> {
    b.borrow().tabs.iter().find(|t| t.id == id).map(|t| t.view.clone())
}

fn with_tab<F: FnOnce(&mut Tab)>(b: &B, id: u32, f: F) {
    if let Some(t) = b.borrow_mut().tabs.iter_mut().find(|t| t.id == id) {
        f(t);
    }
}

/// The sync server's own web page (the start page's "Server dashboard").
fn dashboard_url(b: &B) -> String {
    s_str(&b.borrow().settings, "sync.server").trim_end_matches('/').to_string()
}

fn icon_button(icon: &str, tip: &str) -> gtk::Button {
    icons::button(icon, tip)
}

fn make_tab_widget(b: &B, id: u32) -> TabW {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    root.add_css_class("mb-tab");
    let icon = gtk::Image::new();
    icon.set_pixel_size(16);
    icon.set_visible(false);
    let glyph = icons::icon("globe", 16);
    let spin = gtk::Spinner::new();
    spin.set_visible(false);
    let label = gtk::Label::new(Some("New Tab"));
    label.set_hexpand(true);
    label.set_xalign(0.0);
    label.set_ellipsize(pango::EllipsizeMode::End);
    label.set_width_chars(1);
    label.set_max_width_chars(1);
    // the tab's width comes from refresh(); it must not grab the whole strip
    root.set_hexpand(false);
    let audio = icon_button("volume", "Mute or unmute this tab");
    audio.add_css_class("mb-x");
    audio.set_visible(false);
    let close = icon_button("x", "Close tab (Ctrl+W)");
    close.add_css_class("mb-x");
    root.append(&icon);
    root.append(&glyph);
    root.append(&spin);
    root.append(&label);
    root.append(&audio);
    root.append(&close);

    {
        let b = b.clone();
        close.connect_clicked(move |_| close_tab(&b, id));
    }
    {
        let b = b.clone();
        audio.connect_clicked(move |_| mute_tab(&b, id));
    }
    // left click: switch (or scroll to top when already active); right: menu; middle: close
    let click = gtk::GestureClick::new();
    click.set_button(0);
    {
        let b = b.clone();
        click.connect_pressed(move |g, _, x, y| match g.current_button() {
            1 => {
                if b.borrow().active == id {
                    if s_bool(&b.borrow().settings, "tabs.clickTabScrollsTop", true) {
                        if let Some(v) = tab_view(&b, id) {
                            v.run_js("window.scrollTo({top:0,behavior:'smooth'})");
                        }
                    }
                } else {
                    switch_tab(&b, id);
                }
            }
            3 => tab_menu(&b, id, x, y),
            _ => {}
        });
    }
    {
        let b = b.clone();
        click.connect_released(move |g, _, _, _| {
            if g.current_button() == 2 {
                close_tab(&b, id);
            }
        });
    }
    root.add_controller(click);

    // drag a tab onto another tab to move it there (hold it over the middle for 0.7 s to stack them),
    // onto a page to split or tear off, or out of every window for a window of its own
    let ds = gtk::DragSource::new();
    ds.set_actions(gdk::DragAction::MOVE);
    ds.connect_prepare(move |_, _, _| Some(gdk::ContentProvider::for_value(&id.to_value())));
    {
        let root = root.clone();
        let b = b.clone();
        ds.connect_drag_begin(move |src, _| {
            let p = gtk::WidgetPaintable::new(Some(&root));
            src.set_icon(Some(&p), 20, 16);
            drag_started(&b, id);
        });
    }
    {
        let b = b.clone();
        ds.connect_drag_cancel(move |_, _, reason| {
            if reason == gdk::DragCancelReason::UserCancelled {
                b.borrow_mut().drag.user_cancel = true;
            }
            // no "snap back" animation when the tab is about to get its own window
            reason == gdk::DragCancelReason::NoTarget
        });
    }
    {
        let b = b.clone();
        ds.connect_drag_end(move |_, _, _| drag_finished(&b, id));
    }
    root.add_controller(ds);
    let dt = gtk::DropTarget::new(u32::static_type(), gdk::DragAction::MOVE);
    {
        let b = b.clone();
        dt.connect_motion(move |t, x, _| {
            let w = t.widget().map_or(1.0, |w| w.width().max(1) as f64);
            tab_drag_over(&b, id, x / w);
            gdk::DragAction::MOVE
        });
    }
    {
        let b = b.clone();
        dt.connect_leave(move |_| tab_drag_leave(&b, id));
    }
    {
        let b = b.clone();
        dt.connect_drop(move |t, v, x, _| {
            let Ok(from) = v.get::<u32>() else { return false };
            let after = t.widget().is_some_and(|w| x > w.width() as f64 / 2.0);
            let stack = {
                let mut br = b.borrow_mut();
                br.drag.taken = true;
                let ready = br.drag.dwell.is_some_and(|d| d.0 == id && d.1);
                br.drag.dwell = None;
                ready
            };
            tab_drag_leave(&b, id);
            let dst = tab_win(&b.borrow(), id);
            let b = b.clone();
            glib::idle_add_local_once(move || {
                if from == id {
                    return;
                }
                move_to_window(&b, from, dst, Some((id, after)));
                if stack {
                    extra::stack_tabs(&b, from, id);
                }
            });
            true
        });
    }
    root.add_controller(dt);
    TabW { root, icon, glyph, spin, label, audio, close }
}

fn move_tab(b: &B, from: u32, to: u32, after: bool) {
    if from == to {
        return;
    }
    {
        let mut br = b.borrow_mut();
        let Some(pos) = br.tabs.iter().position(|t| t.id == from) else { return };
        let t = br.tabs.remove(pos);
        let target = br.tabs.iter().position(|x| x.id == to).map(|i| if after { i + 1 } else { i }).unwrap_or(br.tabs.len());
        br.tabs.insert(target, t);
    }
    push(b);
    schedule_save(b);
}

/// A tab drag started: show every window's drop zones over the page.
fn drag_started(b: &B, id: u32) {
    let uis: Vec<Rc<Ui>> = {
        let mut br = b.borrow_mut();
        br.drag = DragSt { src: Some(id), token: br.drag.token, ..Default::default() };
        br.wins.iter().map(|w| w.ui.clone()).collect()
    };
    for ui in uis {
        ui.drop_zone.set_visible(true);
    }
}

/// The drag is over: nothing of ours took it (dropped outside every window, or the page swallowed it)
/// means the tab gets a window of its own.
fn drag_finished(b: &B, id: u32) {
    let (taken, user, uis) = {
        let mut br = b.borrow_mut();
        let d = std::mem::take(&mut br.drag);
        br.drag.token = d.token + 1;
        (d.taken, d.user_cancel, br.wins.iter().map(|w| w.ui.clone()).collect::<Vec<_>>())
    };
    for ui in uis {
        ui.drop_zone.set_visible(false);
        split::zone_hot(&ui, None);
    }
    let all: Vec<gtk::Box> = b.borrow().tabs.iter().map(|t| t.w.root.clone()).collect();
    for r in all {
        for c in ["mb-dropbefore", "mb-dropafter", "mb-stackdrop"] {
            r.remove_css_class(c);
        }
    }
    if !taken && !user {
        let b = b.clone();
        glib::idle_add_local_once(move || move_to_window(&b, id, None, None));
    }
}

/// A dragged tab is over tab `id` at `frac` of its width: show where it lands, and after 0.7 s over the
/// middle, that it will stack.
fn tab_drag_over(b: &B, id: u32, frac: f64) {
    let Some((root, can_stack)) = ({
        let br = b.borrow();
        let src = br.drag.src;
        br.tabs.iter().find(|t| t.id == id).map(|t| {
            let src_pinned = src.and_then(|s| br.tabs.iter().find(|x| x.id == s)).is_some_and(|x| x.pinned);
            (t.w.root.clone(), !t.pinned && !src_pinned && src != Some(id))
        })
    }) else {
        return;
    };
    let middle = can_stack && (0.25..0.75).contains(&frac);
    let ready = {
        let mut br = b.borrow_mut();
        if !middle {
            if br.drag.dwell.is_some_and(|d| d.0 == id) {
                br.drag.dwell = None;
            }
            false
        } else {
            match br.drag.dwell {
                Some((t, r, _)) if t == id => r,
                _ => {
                    br.drag.token += 1;
                    let tok = br.drag.token;
                    br.drag.dwell = Some((id, false, tok));
                    let b = b.clone();
                    glib::timeout_add_local_once(Duration::from_millis(700), move || {
                        let root = {
                            let mut br = b.borrow_mut();
                            match br.drag.dwell {
                                Some((t, _, k)) if t == id && k == tok => {
                                    br.drag.dwell = Some((id, true, tok));
                                    br.tabs.iter().find(|t| t.id == id).map(|t| t.w.root.clone())
                                }
                                _ => None,
                            }
                        };
                        if let Some(r) = root {
                            r.remove_css_class("mb-dropbefore");
                            r.remove_css_class("mb-dropafter");
                            r.add_css_class("mb-stackdrop");
                        }
                    });
                    false
                }
            }
        }
    };
    if ready {
        return;
    }
    root.remove_css_class("mb-stackdrop");
    let (on, off) = if frac > 0.5 { ("mb-dropafter", "mb-dropbefore") } else { ("mb-dropbefore", "mb-dropafter") };
    root.add_css_class(on);
    root.remove_css_class(off);
}

fn tab_drag_leave(b: &B, id: u32) {
    let root = {
        let mut br = b.borrow_mut();
        if br.drag.dwell.is_some_and(|d| d.0 == id) {
            br.drag.dwell = None;
        }
        br.tabs.iter().find(|t| t.id == id).map(|t| t.w.root.clone())
    };
    if let Some(r) = root {
        for c in ["mb-dropbefore", "mb-dropafter", "mb-stackdrop"] {
            r.remove_css_class(c);
        }
    }
}

/// Duplicate a tab with its back/forward history (WebKit's session state), as other browsers do.
fn duplicate_tab(b: &B, id: u32) {
    let Some((src, url, private, pending)) = b.borrow().tabs.iter().find(|t| t.id == id).map(|t| (t.view.clone(), t.url.clone(), t.private, t.pending.clone())) else { return };
    let state = if pending.is_none() { src.session_state() } else { None };
    let url = pending.unwrap_or(url);
    let Some(state) = state else {
        new_tab(b, Some(&url), private, false);
        return;
    };
    // made without loading anything (a first page would stay in the history), then given the old tab's history
    let nv = open_tab(b, NewTab { url: Some(&url), private, background: true, lazy: true, ..Default::default() });
    let Some(nid) = b.borrow_mut().tabs.iter_mut().find(|t| t.view == nv).map(|t| {
        t.pending = None;
        t.id
    }) else {
        return;
    };
    nv.restore_session_state(&state);
    match nv.back_forward_list().and_then(|l| l.current_item()) {
        Some(item) => {
            nv.go_to_back_forward_list_item(&item);
        }
        None => nv.load_uri(&url),
    }
    switch_tab(b, nid);
}

fn new_tab(b: &B, url: Option<&str>, private: bool, background: bool) -> WebView {
    open_tab(b, NewTab { url, private, background, ..Default::default() })
}

#[derive(Default)]
struct NewTab<'a> {
    url: Option<&'a str>,
    private: bool,
    background: bool,
    /// opened by a page (window.open / target=_blank): shares its web process
    related: Option<&'a WebView>,
    /// window to open in (default: the focused one)
    win: Option<u32>,
    opener: Option<u32>,
    /// restore without loading until the tab is first shown
    lazy: bool,
    title: Option<String>,
    /// always append (session restore)
    at_end: bool,
}

fn open_tab(b: &B, o: NewTab) -> WebView {
    let NewTab { url, background, related, opener, lazy, title, at_end, .. } = o;
    let Some((id, ctx, ns, hook, root, ui, target, wid, private)) = ({
        let mut br = b.borrow_mut();
        let wid = o.win.unwrap_or(br.cur);
        let win_private = br.wins.iter().find(|w| w.id == wid).map(|w| w.private);
        win_private.map(|wp| {
            let private = o.private || wp;
            let id = br.next;
            br.next += 1;
            let target = url.map(|u| u.to_string()).unwrap_or_else(|| new_tab_url(&br));
            let ui = win_ui(&br, wid).unwrap();
            (id, br.ctx.clone(), if private { br.pns.clone() } else { br.ns.clone() }, br.hook.clone(), br.root.clone(), ui, target, wid, private)
        })
    }) else {
        return WebView::new();
    };
    let view = match related {
        // pages opened by window.open / target=_blank must share the opener's web process
        Some(r) => WebView::builder().related_view(r).build(),
        None => {
            let ucm = make_ucm(&hook, id, &root);
            extra::attach_filter(b, id, &ucm);
            WebView::builder().web_context(&ctx).network_session(&ns).user_content_manager(&ucm).build()
        }
    };
    if let Some(s) = WebViewExt::settings(&view) {
        s.set_enable_smooth_scrolling(true);
        s.set_enable_developer_extras(true);
        s.set_javascript_can_open_windows_automatically(true);
        // page errors show in the terminal the browser was started from
        s.set_enable_write_console_messages_to_stdout(true);
    }
    view.set_hexpand(true);
    view.set_vexpand(true);
    ctxmenu::attach(b, &view, id);
    ctxmenu::set_default(b, &view);

    {
        let b = b.clone();
        view.connect_title_notify(move |v| {
            let t = v.title().map(|s| s.to_string()).unwrap_or_default();
            let url = v.uri().map(|s| s.to_string()).unwrap_or_default();
            if t.is_empty() && url.is_empty() {
                return; // the page's process crashed (see the address below)
            }
            with_tab(&b, id, |tab| tab.title = t.clone());
            if is_web(&url) {
                let mut br = b.borrow_mut();
                if let Some(h) = br.history.iter_mut().rev().take(5).find(|h| h["url"].as_str() == Some(&url)) {
                    h["title"] = json!(t);
                }
            }
            push(&b);
        });
    }
    {
        let b = b.clone();
        view.connect_uri_notify(move |v| {
            // WebKit empties the address when the page's process crashes: keep ours, or the tab would show no
            // address and be missing from the saved session (so also after a restart)
            let u = v.uri().map(|s| s.to_string()).unwrap_or_default();
            if !u.is_empty() {
                with_tab(&b, id, |t| t.url = u);
            }
            push(&b);
        });
    }
    {
        let b = b.clone();
        view.connect_favicon_notify(move |_| push(&b));
    }
    {
        let b = b.clone();
        view.connect_is_playing_audio_notify(move |v| {
            let background = !b.borrow().wins.iter().any(|w| w.active == id);
            if background && v.is_playing_audio() && s_bool(&b.borrow().settings, "tabs.pauseBackgroundVideo", false) {
                v.run_js(PAUSE_VIDEO_JS);
            }
            push(&b);
        });
    }
    {
        let b = b.clone();
        view.connect_estimated_load_progress_notify(move |v| {
            let p = v.estimated_load_progress();
            with_tab(&b, id, |t| t.progress = p);
            push(&b);
        });
    }
    // problems that are hard to see otherwise go to mbrowser.log (More tools > Open log file)
    view.connect_load_failed(move |_, _, uri, e| {
        if !e.matches(webkit6::NetworkError::Cancelled) && !e.matches(webkit6::PolicyError::FrameLoadInterruptedByPolicyChange) {
            log::log(&format!("tab {id}: load failed {uri}: {e}"));
        }
        false
    });
    {
        let b = b.clone();
        view.connect_web_process_terminated(move |v, why| {
            log::log(&format!("tab {id}: page process ended ({why:?}) {}", v.uri().map(|s| s.to_string()).unwrap_or_default()));
            let b = b.clone();
            glib::idle_add_local_once(move || update::check_webkit(&b, true));
        });
    }
    {
        let b = b.clone();
        view.connect_load_changed(move |v, ev| {
            match ev {
                LoadEvent::Started => with_tab(&b, id, |t| t.loading = true),
                LoadEvent::Committed => {
                    let u = v.uri().map(|s| s.to_string()).unwrap_or_default();
                    with_tab(&b, id, |t| t.url = u.clone());
                    pwui::page_changed(&b, id);
                    // "Identify this page as": a site with its own identity loads again with it
                    if ctxmenu::apply(&b, v, &u) {
                        v.reload();
                    }
                    apply_zoom(&b, v, &u);
                    hide_cookie_banners(&b, v);
                    let private = b.borrow().tabs.iter().find(|t| t.id == id).is_some_and(|t| t.private);
                    if is_web(&u) && !private {
                        b.borrow_mut().history.push(json!({"url": u, "title": "", "time": now_ms()}));
                        schedule_save(&b);
                    }
                }
                LoadEvent::Finished => {
                    with_tab(&b, id, |t| {
                        t.loading = false;
                        t.readable = false;
                        t.reader_on = false;
                    });
                    extra::detect_reader(&b, id);
                    hide_cookie_banners(&b, v);
                    thumbs::page_loaded(&b, id);
                    // the page took the keyboard while loading: give it back to the address bar
                    let refocus = {
                        let mut br = b.borrow_mut();
                        let hit = br.x.focus_url_tab == Some(id);
                        if hit {
                            br.x.focus_url_tab = None;
                        }
                        hit && br.wins.iter().any(|w| w.active == id) && !br.url_dirty
                    };
                    if refocus {
                        if let Some(ui) = tab_ui(&b, id) {
                            ui.url.grab_focus();
                        }
                    }
                }
                _ => {}
            }
            push(&b);
        });
    }
    {
        let b = b.clone();
        view.connect_mouse_target_changed(move |_, hit, _| {
            let link = if hit.context_is_link() { hit.link_uri().map(|s| s.to_string()).unwrap_or_default() } else { String::new() };
            let img = if hit.context_is_image() { hit.image_uri().map(|s| s.to_string()).unwrap_or_default() } else { String::new() };
            let edit = hit.context_is_editable() || hit.context_is_selection();
            with_tab(&b, id, |t| {
                t.hover = link;
                t.hit_img = img;
                t.hit_edit = edit;
            });
            push(&b);
        });
    }
    {
        let b = b.clone();
        view.connect_create(move |v, _| {
            let (p, w) = b.borrow().tabs.iter().find(|t| t.id == id).map(|t| (t.private, t.win)).unwrap_or((false, 0));
            let nv = open_tab(&b, NewTab { private: p, related: Some(v), win: Some(w), opener: Some(id), ..Default::default() });
            Some(nv.upcast::<gtk::Widget>())
        });
    }
    {
        let b = b.clone();
        view.connect_close(move |_| close_tab(&b, id));
    }
    {
        let b = b.clone();
        view.connect_decide_policy(move |_, d, kind| {
            // files the page cannot show (or sent as attachments) are downloaded
            if kind == webkit6::PolicyDecisionType::Response {
                if let Some(rd) = d.downcast_ref::<webkit6::ResponsePolicyDecision>() {
                    let attachment = rd.response().and_then(|r| r.http_headers()).and_then(|h| h.one("Content-Disposition")).is_some_and(|v| v.to_lowercase().starts_with("attachment"));
                    if (!rd.is_mime_type_supported() || attachment) && rd.is_main_frame_main_resource() {
                        d.download();
                        return true;
                    }
                }
                return false;
            }
            if kind != webkit6::PolicyDecisionType::NavigationAction && kind != webkit6::PolicyDecisionType::NewWindowAction {
                return false;
            }
            let Some(nd) = d.downcast_ref::<webkit6::NavigationPolicyDecision>() else { return false };
            let uri = nd.navigation_action().and_then(|a| a.request()).and_then(|r| r.uri()).map(|s| s.to_string()).unwrap_or_default();
            // middle-click (or Ctrl+click) on a link opens it in a new tab: in the background or in front as
            // tabs.middleClick says (default background), Shift held = the other way
            let click = nd.navigation_action().and_then(|a| {
                let ctrl = a.modifiers() & gdk::ModifierType::CONTROL_MASK.bits() != 0;
                let shift = a.modifiers() & gdk::ModifierType::SHIFT_MASK.bits() != 0;
                (a.navigation_type() == webkit6::NavigationType::LinkClicked && (a.mouse_button() == 2 || (a.mouse_button() == 1 && ctrl)))
                    .then_some(shift)
            });
            if let (Some(shift), true) = (click, is_web(&uri)) {
                let background = (s_str(&b.borrow().settings, "tabs.middleClick") != "foreground") != shift;
                d.ignore();
                let private = b.borrow().tabs.iter().find(|t| t.id == id).is_some_and(|t| t.private);
                let win = tab_win(&b.borrow(), id);
                let b = b.clone();
                glib::idle_add_local_once(move || {
                    open_tab(&b, NewTab { url: Some(&uri), private, background, win, opener: Some(id), ..Default::default() });
                });
                return true;
            }
            let scheme = uri.split(':').next().unwrap_or("").to_lowercase();
            if uri.is_empty() || INTERNAL_SCHEMES.contains(&scheme.as_str()) {
                return false;
            }
            d.ignore();
            external_link(&b, &uri);
            // a link with target=_blank left an empty tab behind: close it
            let b = b.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                let empty = b.borrow().tabs.iter().find(|t| t.id == id).is_some_and(|t| {
                    t.opener.is_some() && t.view.back_forward_list().and_then(|l| l.back_item()).is_none() && t.view.uri().map_or(true, |u| u.is_empty() || u == "about:blank" || !is_web(&u))
                });
                if empty {
                    close_tab(&b, id);
                }
            });
            true
        });
    }
    {
        let b = b.clone();
        view.connect_enter_fullscreen(move |_| {
            if let Some(ui) = tab_ui(&b, id) {
                ui.toolbar.set_visible(false);
                ui.win.fullscreen();
            }
            false
        });
    }
    {
        let b = b.clone();
        view.connect_leave_fullscreen(move |_| {
            if let Some(ui) = tab_ui(&b, id) {
                ui.toolbar.set_visible(true);
                ui.win.unfullscreen();
            }
            false
        });
    }
    if let Some(fc) = view.find_controller() {
        let b1 = b.clone();
        fc.connect_counted_matches(move |_, n| {
            let Some(ui) = tab_ui(&b1, id) else { return };
            ui.find_count.set_text(&if n == 1 { "1 match".to_string() } else { format!("{n} matches") });
        });
        let b2 = b.clone();
        fc.connect_failed_to_find_text(move |_| {
            let Some(ui) = tab_ui(&b2, id) else { return };
            ui.find_count.set_text("No matches");
        });
    }

    let w = make_tab_widget(b, id);
    ui.stack.add_named(&view, Some(&id.to_string()));
    let lazy = lazy && related.is_none();
    b.borrow_mut().tabs.push(Tab {
        id, view: view.clone(), title: title.unwrap_or_default(), url: target.clone(), loading: false, progress: 0.0, pinned: false, private, muted: false,
        hover: String::new(), custom: None, group: None, readable: false, reader_on: false, win: wid, opener, pending: if lazy { Some(target.clone()) } else { None }, hit_img: String::new(), hit_edit: false, w,
    });
    // where it goes: after the tab it came from for links (and with tabs.newTabPosition = afterCurrent), else at the end
    if !at_end {
        let mut br = b.borrow_mut();
        let after_current = s_str(&br.settings, "tabs.newTabPosition") == "afterCurrent";
        let anchor = opener.or(if after_current { br.wins.iter().find(|w| w.id == wid).map(|w| w.active) } else { None });
        if let Some(p) = anchor.and_then(|a| br.tabs.iter().position(|t| t.id == a)) {
            let t = br.tabs.pop().unwrap();
            let mut at = p + 1;
            while at < br.tabs.len() && br.tabs[at].pinned && br.tabs[at].win == wid {
                at += 1;
            }
            let n = br.tabs.len();
            br.tabs.insert(at.min(n), t);
        }
    }
    if !background {
        switch_tab(b, id);
    }
    if related.is_none() && !lazy {
        view.load_uri(&target);
    }
    // a new blank tab puts the cursor in the address bar (tabs.newTabFocus = address)
    let focus_addr = s_str(&b.borrow().settings, "tabs.newTabFocus") != "page";
    if target.starts_with("my://start") && !background && focus_addr {
        b.borrow_mut().x.focus_url_tab = Some(id);
        let u = ui.url.clone();
        glib::idle_add_local_once(move || {
            u.grab_focus();
        });
    }
    push(b);
    view
}

const PAUSE_VIDEO_JS: &str = "(()=>{document.querySelectorAll('video').forEach(v=>{if(!v.paused&&!v.ended){v.__mbPaused=true;v.pause();}});})()";
const RESUME_VIDEO_JS: &str = "(()=>{document.querySelectorAll('video').forEach(v=>{if(v.__mbPaused){v.__mbPaused=false;v.play().catch(()=>{});}});})()";

fn switch_tab(b: &B, id: u32) {
    let Some((wid, ui, prev, pending, is_cur)) = ({
        let mut br = b.borrow_mut();
        let found = br.tabs.iter_mut().find(|t| t.id == id).map(|t| (t.win, t.pending.take()));
        found.and_then(|(wid, pending)| {
            let prev = br.wins.iter().find(|w| w.id == wid).map(|w| w.active).unwrap_or(0);
            win_ui(&br, wid).map(|ui| (wid, ui, prev, pending, br.cur == wid))
        })
    }) else {
        return;
    };
    {
        let mut br = b.borrow_mut();
        set_win_active(&mut br, wid, id);
        if is_cur {
            br.url_dirty = false;
        }
    }
    if prev != id && s_bool(&b.borrow().settings, "tabs.pauseBackgroundVideo", false) {
        if let Some(v) = tab_view(b, prev) {
            v.run_js(PAUSE_VIDEO_JS);
        }
        if let Some(v) = tab_view(b, id) {
            v.run_js(RESUME_VIDEO_JS);
        }
    }
    if let (Some(u), Some(v)) = (pending, tab_view(b, id)) {
        v.load_uri(&u);
    }
    split::show(b, wid, id);
    ui.sug_pop.popdown();
    if is_cur && ui.find_rev.reveals_child() {
        close_find(b, false);
    }
    if let Some(v) = tab_view(b, id) {
        v.grab_focus();
    }
    scroll_to_tab(b, id);
    push(b);
}

fn scroll_to_tab(b: &B, id: u32) {
    let b = b.clone();
    glib::idle_add_local_once(move || {
        let (ui, w) = {
            let br = b.borrow();
            (tab_win(&br, id).and_then(|w| win_ui(&br, w)), br.tabs.iter().find(|t| t.id == id).map(|t| t.w.root.clone()))
        };
        let (Some(ui), Some(w)) = (ui, w) else { return };
        let adj = ui.strip_scroll.hadjustment();
        if let Some(p) = w.compute_point(&ui.strip, &gtk::graphene::Point::new(0.0, 0.0)) {
            let (x, ww) = (p.x() as f64, w.width() as f64);
            if x < adj.value() {
                adj.set_value(x);
            } else if x + ww > adj.value() + adj.page_size() {
                adj.set_value(x + ww - adj.page_size());
            }
        }
    });
}

fn close_tab(b: &B, id: u32) {
    pwui::tab_closed(id);
    let Some(wid) = tab_win(&b.borrow(), id) else { return };
    let (alone, windows) = {
        let br = b.borrow();
        (br.tabs.iter().filter(|t| t.win == wid).count() == 1, br.wins.len())
    };
    if alone {
        if windows > 1 {
            // the last tab of one of several windows closes that window
            if let Some(ui) = tab_ui(b, id) {
                ui.win.close();
            }
            return;
        }
        // the last tab of the last window leaves a fresh speed dial instead of closing the browser
        // (tabs.lastTabSpeedDial off: closing it quits)
        if !s_bool(&b.borrow().settings, "tabs.lastTabSpeedDial", true) {
            if let Some(ui) = tab_ui(b, id) {
                ui.win.close();
            }
            return;
        }
        open_tab(b, NewTab { win: Some(wid), ..Default::default() });
    }
    split::remove(b, id);
    let (ui, view, next) = {
        let mut br = b.borrow_mut();
        let Some(pos) = br.tabs.iter().position(|t| t.id == id) else { return };
        let siblings: Vec<u32> = br.tabs.iter().filter(|t| t.win == wid).map(|t| t.id).collect();
        let t = br.tabs.remove(pos);
        if is_web(&t.url) && !t.private {
            let (u, ti) = (t.url.clone(), t.title.clone());
            remember_closed(&mut br, &u, &ti);
        }
        extra::prune_stacks(&mut br);
        let was_active = br.wins.iter().any(|w| w.id == wid && w.active == id);
        // tabs.afterClose: the neighbour on the left (default), on the right, or the tab it was opened from
        let after = s_str(&br.settings, "tabs.afterClose");
        let next = if was_active {
            let i = siblings.iter().position(|x| *x == id).unwrap_or(0);
            let left = if i > 0 { siblings.get(i - 1).copied() } else { None };
            let right = siblings.get(i + 1).copied();
            match after.as_str() {
                "right" => right.or(left),
                "opener" => t.opener.filter(|o| siblings.contains(o)).or(right).or(left),
                _ => left.or(right),
            }
        } else {
            None
        };
        (win_ui(&br, wid), t.view.clone(), next)
    };
    if let Some(n) = next {
        switch_tab(b, n);
    }
    if let Some(ui) = ui {
        ui.stack.remove(&view);
    }
    view.try_close();
    push(b);
    schedule_save(b);
}

/// Back, or for a tab opened from a link with nowhere to go back to: close it and return to its opener.
fn go_back(b: &B) {
    let Some((v, opener, id)) = ({
        let br = b.borrow();
        br.tabs.iter().find(|t| t.id == br.active).map(|t| (t.view.clone(), t.opener, t.id))
    }) else {
        return;
    };
    if v.can_go_back() {
        v.go_back();
    } else if let Some(o) = opener {
        if b.borrow().tabs.iter().any(|t| t.id == o) {
            close_tab(b, id);
            switch_tab(b, o);
        }
    }
}

fn go(b: &B, text: &str) {
    let mut st = b.borrow().settings.clone();
    if let Some(t) = b.borrow_mut().x.engine_temp.take() {
        st["search"]["default"] = json!(t);
    }
    let url = normalize(&st, text);
    b.borrow_mut().url_dirty = false;
    if let Some(v) = active_view(b) {
        v.load_uri(&url);
        v.grab_focus();
    }
}

fn reopen_closed(b: &B) {
    let n = b.borrow().closed.len();
    if n > 0 {
        reopen_closed_at(b, n - 1);
    }
}

/// Reopen one entry of the recently closed list (index into `Br.closed`).
pub fn reopen_closed_at(b: &B, idx: usize) {
    let c = {
        let mut br = b.borrow_mut();
        if idx >= br.closed.len() {
            return;
        }
        br.closed.remove(idx)
    };
    if let Some(u) = c["url"].as_str() {
        new_tab(b, Some(u), false, false);
    }
    schedule_save(b);
}

fn cycle(b: &B, dir: i32) {
    let target = {
        let br = b.borrow();
        let ids: Vec<u32> = br.tabs.iter().filter(|t| t.win == br.cur).map(|t| t.id).collect();
        let n = ids.len() as i32;
        if n < 2 {
            return;
        }
        let i = ids.iter().position(|t| *t == br.active).unwrap_or(0) as i32;
        ids[((i + dir + n) % n) as usize]
    };
    switch_tab(b, target);
}

fn default_zoom(br: &Br) -> f64 {
    br.settings["pages"]["defaultZoom"].as_f64().unwrap_or(100.0).clamp(25.0, 500.0) / 100.0
}

/// Each site keeps its own zoom (pages.defaultZoom for the rest).
fn apply_zoom(b: &B, v: &WebView, url: &str) {
    let z = {
        let br = b.borrow();
        br.zooms.get(&host_of(url)).copied().unwrap_or_else(|| default_zoom(&br))
    };
    if (v.zoom_level() - z).abs() > 0.001 {
        v.set_zoom_level(z);
    }
}

/// Cookie pop-ups (privacy.hideCookieBanners, off by default since Dec 13): the same script as the Electron and Android
/// versions, run when a page starts and again when it has loaded (it only runs once per page).
/// A site whose shield is off (privacy.allowSites) is left alone too: hiding a banner can leave a page
/// blurred or unusable (omniplex.ie), and the shield is the one-click way out.
fn hide_cookie_banners(b: &B, v: &WebView) {
    let u = v.uri().map(|s| s.to_string()).unwrap_or_default();
    let (on, root) = {
        let br = b.borrow();
        let site = extra::site_key(&u);
        (s_bool(&br.settings, "privacy.hideCookieBanners", false) && (site.is_empty() || !extra::site_allowed(&br.settings, &site)), br.root.clone())
    };
    if !on || !(u.starts_with("http://") || u.starts_with("https://")) {
        return;
    }
    if let Ok(js) = std::fs::read_to_string(root.join("assets/cookiehide.js")) {
        v.run_js(&js);
    }
}

/// Set the active tab's zoom (1.0 = 100 %), remembered for its site.
fn zoom_to(b: &B, z: f64) {
    let Some((v, url)) = ({
        let br = b.borrow();
        br.tabs.iter().find(|t| t.id == br.active).map(|t| (t.view.clone(), t.url.clone()))
    }) else {
        return;
    };
    let z = (z * 100.0).round() / 100.0;
    if (v.zoom_level() - z).abs() < 0.001 {
        return;
    }
    b.borrow_mut().zooms.insert(host_of(&url), z.clamp(0.25, 5.0));
    v.set_zoom_level(z.clamp(0.25, 5.0));
    schedule_save(b);
    push(b);
}

fn zoom(b: &B, dir: i32) {
    let Some((v, url)) = ({
        let br = b.borrow();
        br.tabs.iter().find(|t| t.id == br.active).map(|t| (t.view.clone(), t.url.clone()))
    }) else {
        return;
    };
    let host = host_of(&url);
    let z = if dir == 0 {
        b.borrow_mut().zooms.remove(&host);
        default_zoom(&b.borrow())
    } else {
        let z = ((v.zoom_level() + 0.1 * dir as f64) * 100.0).round() / 100.0;
        let z = z.clamp(0.25, 5.0);
        b.borrow_mut().zooms.insert(host, z);
        z
    };
    v.set_zoom_level(z);
    schedule_save(b);
    push(b);
}

fn mute_tab(b: &B, id: u32) {
    let v = {
        let mut br = b.borrow_mut();
        br.tabs.iter_mut().find(|t| t.id == id).map(|t| {
            t.muted = !t.muted;
            (t.view.clone(), t.muted)
        })
    };
    if let Some((v, m)) = v {
        v.set_is_muted(m);
    }
    push(b);
}

// ---------------------------------------------------------------- menus

type Item = (String, Box<dyn Fn()>);

fn item(label: &str, f: impl Fn() + 'static) -> Item {
    (label.to_string(), Box::new(f))
}

/// A small popup menu of flat buttons. "-" makes a separator.
fn popup_menu(parent: &impl IsA<gtk::Widget>, at: Option<(f64, f64)>, items: Vec<Item>) {
    popup_menu_icons(parent, at, items.into_iter().map(|i| (i, None)).collect());
}

/// Like popup_menu, with an optional picture at the start of each row.
fn popup_menu_icons(parent: &impl IsA<gtk::Widget>, at: Option<(f64, f64)>, items: Vec<(Item, Option<gtk::Widget>)>) {
    let pop = gtk::Popover::new();
    pop.set_has_arrow(false);
    pop.add_css_class("mb-menu");
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let any_icon = items.iter().any(|x| x.1.is_some());
    for ((label, f), icon) in items {
        if label == "-" {
            bx.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            continue;
        }
        // a label starting with \u{1} is shown but cannot be clicked (a status line)
        let disabled = label.starts_with('\u{1}');
        let label = label.trim_start_matches('\u{1}').to_string();
        let (text, keys) = label.split_once('\t').unwrap_or((label.as_str(), ""));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 24);
        if any_icon {
            // keep the names lined up when a site has no icon (yet)
            let slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            slot.set_size_request(16, 16);
            slot.set_valign(gtk::Align::Center);
            if let Some(i) = icon {
                slot.append(&i);
            }
            row.set_spacing(10);
            row.append(&slot);
        }
        let l = gtk::Label::new(Some(text));
        l.set_xalign(0.0);
        l.set_hexpand(true);
        row.append(&l);
        if !keys.is_empty() {
            let k = gtk::Label::new(Some(keys));
            k.add_css_class("dim-label");
            row.append(&k);
        }
        let btn = gtk::Button::new();
        btn.set_child(Some(&row));
        btn.add_css_class("flat");
        if disabled {
            btn.set_sensitive(false);
        }
        let p = pop.clone();
        let f = Rc::new(f);
        btn.connect_clicked(move |_| {
            p.popdown();
            let f = f.clone();
            glib::idle_add_local_once(move || (**f)());
        });
        bx.append(&btn);
    }
    pop.set_child(Some(&bx));
    pop.set_parent(parent);
    if let Some((x, y)) = at {
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    }
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    pop.popup();
}

fn open_page(b: &B, url: &str) {
    // reuse a tab that already shows this page
    let found = {
        let br = b.borrow();
        br.tabs.iter().find(|t| t.win == br.cur && t.url.starts_with(url)).map(|t| t.id)
    };
    match found {
        Some(id) => switch_tab(b, id),
        None => {
            new_tab(b, Some(url), false, false);
        }
    }
}

fn main_menu(b: &B) {
    let (ui, zoom_pct) = {
        let br = b.borrow();
        (br.ui.clone(), br.tabs.iter().find(|t| t.id == br.active).map_or(100, |t| (t.view.zoom_level() * 100.0).round() as i64))
    };
    let c = || b.clone();
    let items = vec![
        { let b = c(); item("New tab\tCtrl+T", move || { new_tab(&b, None, false, false); }) },
        { let b = c(); item("New window\tCtrl+N", move || open_window(&b, false)) },
        { let b = c(); item("New private tab\tCtrl+Shift+P", move || { new_tab(&b, None, true, false); }) },
        { let b = c(); item("New private window\tCtrl+Shift+N", move || open_window(&b, true)) },
        { let b = c(); item("Reopen closed tab\tCtrl+Shift+T", move || reopen_closed(&b)) },
        { let b = c(); let btn = ui.tl_btn.clone(); item("All tabs and recently closed\tCtrl+Shift+A", move || tablist::open(&b, &btn)) },
        { let b = c(); item("Split view\tCtrl+Alt+S", move || split::toggle(&b)) },
        item("-", || {}),
        { let b = c(); item("Bookmarks", move || open_page(&b, "my://bookmarks")) },
        { let b = c(); item("History\tCtrl+H", move || open_page(&b, "my://history")) },
        { let b = c(); item("Downloads\tCtrl+J", move || open_page(&b, "my://downloads")) },
        { let b = c(); item("Passwords", move || open_page(&b, "my://passwords")) },
        { let b = c(); item("Notes", move || open_page(&b, "my://notes")) },
        item("-", || {}),
        { let b = c(); item("Find in page\tCtrl+F", move || open_find(&b)) },
        { let b = c(); item("Zoom in\tCtrl++", move || zoom(&b, 1)) },
        { let b = c(); item("Zoom out\tCtrl+-", move || zoom(&b, -1)) },
        { let b = c(); item(&format!("Reset zoom ({zoom_pct}%)\tCtrl+0"), move || zoom(&b, 0)) },
        { let b = c(); item("Translate page", move || translate::toggle(&b)) },
        { let b = c(); item("Print…\tCtrl+P", move || print(&b)) },
        { let b = c(); let m = ui.menu.clone(); item("Identify this page as…", move || ctxmenu::identity_menu(&b, m.upcast_ref())) },
        item("-", || {}),
        { let b = c(); item("More tools\t›", move || more_tools_menu(&b)) },
        item("-", || {}),
        { let b = c(); item("Settings", move || open_page(&b, "my://settings")) },
        { let b = c(); item(&format!("Check for updates\tbuild {}", update::build()), move || update::check(&b, true)) },
        { let b = c(); item("Quit\tCtrl+Q", move || { save_all(&b.borrow()); quit(); }) },
    ];
    popup_menu(&ui.menu, None, items);
}

/// Main menu > More tools (the same list as the Windows build's submenu; GTK popovers have no submenus,
/// so it opens as a second menu at the same place).
fn more_tools_menu(b: &B) {
    let (ui, url, title) = {
        let br = b.borrow();
        let t = br.tabs.iter().find(|t| t.id == br.active);
        (br.ui.clone(), t.map(|t| t.url.clone()).unwrap_or_default(), t.map(|t| t.title.clone()).unwrap_or_default())
    };
    let c = || b.clone();
    let mut items = vec![{ let b = c(); item("Start page", move || open_page(&b, "my://start")) }];
    if is_web(&url) {
        let b = c();
        items.push(item("Add page to speed dial", move || {
            let ok = data::add_speed_dial(&b, &url, &title);
            toast(&b, if ok { "Added to Speed Dial ✓" } else { "Already in Speed Dial" });
        }));
    }
    items.extend([
        item("-", || {}),
        { let b = c(); item("Capture page screenshot\tCtrl+Shift+S", move || screenshot(&b)) },
        { let b = c(); item("Full screen\tF11", move || toggle_fullscreen(&b)) },
        { let b = c(); item("View page source\tCtrl+U", move || view_source(&b)) },
        { let b = c(); item("Developer tools\tF12", move || dev_tools(&b)) },
        item("Open log file", log::open_in_editor),
        item("-", || {}),
        { let b = c(); item("Profiles", move || open_page(&b, "my://profiles")) },
        { let b = c(); item("Library", move || open_page(&b, "my://library")) },
        { let b = c(); item("Import bookmarks and passwords", move || open_page(&b, "my://import")) },
        { let b = c(); item("Server admin", move || {
            // the server's own admin pages (server-admin.html needs Electron's <webview>)
            let server = s_str(&b.borrow().settings, "sync.server").trim_end_matches('/').to_string();
            if server.starts_with("http") { new_tab(&b, Some(&server), false, false); } else { open_page(&b, "my://settings#sync"); }
        }) },
        item("-", || {}),
        { let b = c(); item("Sync now", move || sync::start(&b, None)) },
        { let b = c(); item("Lock profile\tCtrl+Shift+L", move || lock::lock_now(&b)) },
    ]);
    popup_menu(&ui.menu, None, items);
}

/// The address bar's engine button: pick the engine for the next search (or for good with search.rememberSwitched).
fn engine_menu(b: &B, btn: &gtk::Button) {
    let (list, cur) = {
        let br = b.borrow();
        let cur = br.x.engine_temp.clone().unwrap_or_else(|| s_str(&br.settings, "search.default"));
        (br.settings["search"]["engines"].as_array().cloned().unwrap_or_default(), cur)
    };
    let mut items = vec![];
    for e in list {
        let id = e["id"].as_str().unwrap_or("").to_string();
        let nick = e["nick"].as_str().unwrap_or("");
        let label = format!("{}{}{}", e["name"].as_str().unwrap_or(&id), if id == cur { "  ✓" } else { "" }, if nick.is_empty() { String::new() } else { format!("\t{nick}") });
        let icon = favicons::image(b, &favicons::host_for(e["url"].as_str().unwrap_or("")), 16).map(|i| i.upcast::<gtk::Widget>());
        let b = b.clone();
        items.push((item(&label, move || {
            let remember = s_bool(&b.borrow().settings, "search.rememberSwitched", false);
            if remember {
                b.borrow_mut().x.engine_temp = None;
                data::apply_setting(&b, "search.default", json!(id));
            } else {
                let dflt = s_str(&b.borrow().settings, "search.default");
                b.borrow_mut().x.engine_temp = if id == dflt { None } else { Some(id.clone()) };
            }
            push(&b);
            focus_url(&b);
        }), icon));
    }
    popup_menu_icons(btn, None, items);
    // closed without a pick while the address bar is not focused: the button goes away again
    if let Some(pop) = std::iter::successors(btn.first_child(), |w| w.next_sibling()).filter_map(|w| w.downcast::<gtk::Popover>().ok()).last() {
        let (b, btn) = (b.clone(), btn.clone());
        pop.connect_closed(move |_| {
            let (b, btn) = (b.clone(), btn.clone());
            glib::timeout_add_local_once(Duration::from_millis(200), move || {
                if !b.borrow().url_focus {
                    btn.set_visible(false);
                }
            });
        });
    }
}

/// Decode a data: URL picture (profile photos are WebP from the Electron build) into a cairo surface.
fn data_url_surface(url: &str) -> Option<gtk::cairo::ImageSurface> {
    let b64 = url.split_once(",")?.1;
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let (w, h) = (img.width() as i32, img.height() as i32);
    let mut surf = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, w, h).ok()?;
    let stride = surf.stride() as usize;
    {
        let mut data = surf.data().ok()?;
        for (y, row) in img.rows().enumerate() {
            for (x, p) in row.enumerate() {
                let a = p[3] as u32;
                let o = y * stride + x * 4;
                // cairo wants premultiplied BGRA (native-endian ARGB32)
                data[o] = (p[2] as u32 * a / 255) as u8;
                data[o + 1] = (p[1] as u32 * a / 255) as u8;
                data[o + 2] = (p[0] as u32 * a / 255) as u8;
                data[o + 3] = a as u8;
            }
        }
    }
    Some(surf)
}

/// A profile's round picture: its photo, else its emoji on a tint of its colour, else its initial on its colour.
fn avatar_chip(color: &str, avatar: &str, name: &str, size: i32) -> gtk::Widget {
    let color = if color.is_empty() { "#5b8cff" } else { color };
    let rgba = gdk::RGBA::parse(color).unwrap_or(gdk::RGBA::new(0.36, 0.55, 1.0, 1.0));
    let photo = if avatar.starts_with("data:") { data_url_surface(avatar) } else { None };
    let emoji = !avatar.is_empty() && !avatar.starts_with("data:");
    let d = gtk::DrawingArea::new();
    d.set_content_width(size);
    d.set_content_height(size);
    d.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let r = w.min(h) / 2.0;
        cr.arc(w / 2.0, h / 2.0, r, 0.0, std::f64::consts::TAU);
        cr.clip();
        cr.set_source_rgba(rgba.red() as f64, rgba.green() as f64, rgba.blue() as f64, if emoji { 0.33 } else { 1.0 });
        let _ = cr.paint();
        if let Some(p) = &photo {
            // cover: fill the circle, centred
            let (pw, ph) = (p.width() as f64, p.height() as f64);
            let sc = (w / pw).max(h / ph);
            cr.translate((w - pw * sc) / 2.0, (h - ph * sc) / 2.0);
            cr.scale(sc, sc);
            let _ = cr.set_source_surface(p, 0.0, 0.0);
            cr.source().set_filter(gtk::cairo::Filter::Good);
            let _ = cr.paint();
        }
    });
    let o = gtk::Overlay::new();
    o.set_child(Some(&d));
    o.set_halign(gtk::Align::Center);
    o.set_valign(gtk::Align::Center);
    if !avatar.starts_with("data:") || d.width() < 0 {
        let text = if emoji { avatar.to_string() } else { name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into()) };
        let l = gtk::Label::new(Some(&text));
        l.add_css_class(if emoji { "mb-av-emoji" } else { "mb-av-letter" });
        if !emoji {
            let px = (size as f64 * 0.5).round() as i32;
            let attrs = pango::AttrList::new();
            attrs.insert(pango::AttrSize::new_size_absolute(px * pango::SCALE));
            attrs.insert(pango::AttrInt::new_weight(pango::Weight::Bold));
            attrs.insert(pango::AttrColor::new_foreground(65535, 65535, 65535));
            l.set_attributes(Some(&attrs));
        } else {
            let attrs = pango::AttrList::new();
            attrs.insert(pango::AttrSize::new_size_absolute(((size as f64 * 0.6) as i32) * pango::SCALE));
            l.set_attributes(Some(&attrs));
        }
        o.add_overlay(&l);
    }
    o.upcast()
}

/// A filled circle in a colour, with an optional letter: profile avatars and the sync light in menus.
fn dot_icon(color: &str, letter: &str, size: i32) -> gtk::Widget {
    let rgba = gdk::RGBA::parse(color).unwrap_or(gdk::RGBA::new(0.36, 0.55, 1.0, 1.0));
    let letter = letter.to_string();
    let d = gtk::DrawingArea::new();
    d.set_content_width(size);
    d.set_content_height(size);
    d.set_valign(gtk::Align::Center);
    d.set_draw_func(move |_, cr, w, h| {
        let r = w.min(h) as f64 / 2.0;
        cr.set_source_rgba(rgba.red() as f64, rgba.green() as f64, rgba.blue() as f64, 1.0);
        cr.arc(w as f64 / 2.0, h as f64 / 2.0, r, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        if !letter.is_empty() {
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.select_font_face("Sans", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Bold);
            cr.set_font_size(r * 1.1);
            if let Ok(e) = cr.text_extents(&letter) {
                cr.move_to(w as f64 / 2.0 - e.width() / 2.0 - e.x_bearing(), h as f64 / 2.0 - e.height() / 2.0 - e.y_bearing());
                let _ = cr.show_text(&letter);
            }
        }
    });
    d.upcast()
}

/// Synced settings brought another device's colour/picture for this profile (profileMeta): use them.
/// A picture chosen before sync existed was never sent: send it once.
pub fn apply_profile_meta(b: &B, applied: bool) {
    let id = extra::profile_id();
    let (m, upd) = {
        let br = b.borrow();
        (br.settings["profileMeta"].clone(), br.settings["_updated"]["profileMeta"].as_u64().unwrap_or(0))
    };
    let p = extra::profile_info(&id);
    if applied {
        let color = m["color"].as_str().unwrap_or("");
        let avatar = m["avatar"].as_str();
        if color.is_empty() && avatar.map_or(true, |a| a.is_empty()) {
            return;
        }
        let mut o = json!({});
        if !color.is_empty() {
            o["color"] = json!(color);
        }
        if let Some(a) = avatar {
            o["avatar"] = json!(a);
        }
        let _ = extra::profiles_invoke(b, "profiles:update", &[json!(id), o]);
        refresh_profile(b);
    } else if upd == 0 && (p["avatar"].as_str().is_some_and(|a| !a.is_empty()) || p["color"].as_str().is_some_and(|c| !c.is_empty())) {
        data::apply_setting(b, "profileMeta.color", json!(p["color"].as_str().unwrap_or("")));
        data::apply_setting(b, "profileMeta.avatar", json!(p["avatar"].as_str().unwrap_or("")));
    }
}

/// Read this profile's name, colour and picture again (after the Profiles page or a sync changed them).
pub fn refresh_profile(b: &B) {
    let p = extra::profile_info(&extra::profile_id());
    {
        let mut br = b.borrow_mut();
        br.prof_name = p["name"].as_str().unwrap_or("Default").to_string();
        br.prof_av = (p["color"].as_str().unwrap_or("").to_string(), p["avatar"].as_str().unwrap_or("").to_string());
    }
    push(b);
}

/// The profile button: sync state, the other profiles, manage profiles, sync settings, quit this profile.
fn profile_menu(b: &B, btn: &gtk::Button) {
    let cur = extra::profile_id();
    let (signed_in, status) = {
        let br = b.borrow();
        let st = &br.settings;
        (!s_str(st, "sync.server").is_empty() && !s_str(st, "sync.token").is_empty(), sync::status(b))
    };
    let ok = status.starts_with("Last synced");
    let mut items: Vec<(Item, Option<gtk::Widget>)> = vec![];
    if signed_in {
        let mut label = if ok { status.clone() } else { format!("Sync: {status}") };
        // a long error would make the menu as wide as the screen; the full text is in Settings > Sync
        if label.chars().count() > 46 {
            label = label.chars().take(45).collect::<String>() + "…";
        }
        let b2 = b.clone();
        // the status line itself syncs now
        items.push((item(&format!("{label}\tSync now"), move || sync::start(&b2, None)), Some(dot_icon(if ok { "#4cc38a" } else { "#e5534b" }, "", 10))));
    } else {
        let b2 = b.clone();
        items.push((item("Sync not signed in\tSet up…", move || wizard::open(&b2)), Some(dot_icon("#8a8f98", "", 10))));
    }
    items.push((item("-", || {}), None));
    let list = extra::load_profiles();
    for p in list["profiles"].as_array().cloned().unwrap_or_default() {
        let id = p["id"].as_str().unwrap_or("").to_string();
        let name = p["name"].as_str().unwrap_or("Profile").to_string();
        let letter: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
        let _ = &letter;
        let icon = avatar_chip(p["color"].as_str().unwrap_or("#5b8cff"), p["avatar"].as_str().unwrap_or(""), &name, 20);
        let locked = p["pw"].is_object();
        if id == cur {
            items.push((item(&format!("{name}\tthis window"), || {}), Some(icon)));
        } else {
            let label = if locked { format!("{name}\tpassword") } else { name };
            items.push((item(&label, move || extra::spawn_self(&[format!("--profile={id}")], None)), Some(icon)));
        }
    }
    items.push((item("-", || {}), None));
    { let b = b.clone(); items.push((item("Manage profiles…", move || open_page(&b, "my://settings#profiles")), None)); }
    { let b = b.clone(); items.push((item("Sync settings…", move || open_page(&b, "my://settings#sync")), None)); }
    items.push((item("-", || {}), None));
    { let b = b.clone(); items.push((item("Quit this profile\tCtrl+Q", move || { save_all(&b.borrow()); quit(); }), None)); }
    popup_menu_icons(btn, None, items);
    // the button's tooltip would sit on top of the first row
    btn.set_has_tooltip(false);
    if let Some(pop) = std::iter::successors(btn.first_child(), |w| w.next_sibling()).filter_map(|w| w.downcast::<gtk::Popover>().ok()).last() {
        let btn = btn.clone();
        pop.connect_closed(move |_| btn.set_has_tooltip(true));
    }
}

fn tab_menu(b: &B, id: u32, x: f64, y: f64) {
    let Some((root, pinned, muted, url, custom, wid)) =
        b.borrow().tabs.iter().find(|t| t.id == id).map(|t| (t.w.root.clone(), t.pinned, t.muted, t.url.clone(), t.custom.is_some(), t.win))
    else {
        return;
    };
    // other windows, named after their active tab
    let others: Vec<(u32, String)> = {
        let br = b.borrow();
        br.wins
            .iter()
            .filter(|w| w.id != wid)
            .map(|w| (w.id, br.tabs.iter().find(|t| t.id == w.active).map(|t| t.custom.clone().unwrap_or_else(|| t.title.clone())).unwrap_or_default()))
            .collect()
    };
    let c = || b.clone();
    let mut items = vec![
        { let b = c(); item("New tab", move || { new_tab(&b, None, false, false); }) },
        { let b = c(); item("Reload", move || { if let Some(v) = tab_view(&b, id) { v.reload(); } }) },
        { let b = c(); item("Duplicate", move || duplicate_tab(&b, id)) },
        { let b = c(); item(if pinned { "Unpin tab" } else { "Pin tab" }, move || pin_tab(&b, id)) },
        { let b = c(); item(if muted { "Unmute tab" } else { "Mute tab" }, move || mute_tab(&b, id)) },
        { let b = c(); item("Rename tab…", move || rename_tab(&b, id)) },
    ];
    if custom {
        let b = c();
        items.push(item("Reset tab name", move || {
            with_tab(&b, id, |t| t.custom = None);
            push(&b);
            schedule_save(&b);
        }));
    }
    let (grouped, in_split, has_split, many) = {
        let br = b.borrow();
        let w = br.wins.iter().find(|w| w.id == wid);
        (
            br.tabs.iter().find(|t| t.id == id).is_some_and(|t| t.group.is_some()),
            w.is_some_and(|w| w.split.contains(&id)),
            w.is_some_and(|w| !w.split.is_empty()),
            br.tabs.iter().filter(|t| t.win == wid).count() > 1,
        )
    };
    if grouped {
        items.push(item("-", || {}));
        { let b = c(); items.push(item("Remove from stack", move || extra::unstack(&b, id, false))); }
        { let b = c(); items.push(item("Unstack tabs", move || extra::unstack(&b, id, true))); }
    }
    items.push(item("-", || {}));
    if in_split {
        { let b = c(); items.push(item("Remove from split view", move || split::remove(&b, id))); }
        { let b = c(); items.push(item("Close split view", move || split::close(&b, wid))); }
    } else if many {
        let b = c();
        items.push(item(if has_split { "Add to split view" } else { "Open in split view" }, move || split::add(&b, wid, id, false)));
    }
    {
        let b = c();
        items.push(item("Move to new window", move || move_to_window(&b, id, None, None)));
    }
    for (w, title) in others {
        let b = c();
        let short: String = title.chars().take(40).collect();
        items.push(item(&format!("Move to window: {}", if short.is_empty() { "New Tab".into() } else { short }), move || move_to_window(&b, id, Some(w), None)));
    }
    items.push(item("-", || {}));
    items.push({ let b = c(); item("Close tabs to the right", move || {
        let ids: Vec<u32> = { let br = b.borrow(); let mine: Vec<&Tab> = br.tabs.iter().filter(|t| t.win == wid).collect(); let p = mine.iter().position(|t| t.id == id).unwrap_or(0); mine.iter().skip(p + 1).filter(|t| !t.pinned).map(|t| t.id).collect() };
        for i in ids { close_tab(&b, i); }
    }) });
    items.push({ let b = c(); item("Close other tabs", move || {
        let ids: Vec<u32> = b.borrow().tabs.iter().filter(|t| t.win == wid && t.id != id && !t.pinned).map(|t| t.id).collect();
        for i in ids { close_tab(&b, i); }
    }) });
    items.push({ let b = c(); item("Reopen closed tab", move || reopen_closed(&b)) });
    items.push({ let b = c(); item("Close tab", move || close_tab(&b, id)) });
    popup_menu(&root, Some((x, y)), items);
}

fn pin_tab(b: &B, id: u32) {
    {
        let mut br = b.borrow_mut();
        let Some(pos) = br.tabs.iter().position(|t| t.id == id) else { return };
        let mut t = br.tabs.remove(pos);
        t.pinned = !t.pinned;
        // pinned tabs sit together at the start of their window
        let wid = t.win;
        let at = br.tabs.iter().position(|x| x.win == wid && !x.pinned).unwrap_or(br.tabs.len());
        br.tabs.insert(at, t);
    }
    push(b);
    schedule_save(b);
}

fn open_window(b: &B, private: bool) {
    let wid = new_window(b, private);
    open_tab(b, NewTab { win: Some(wid), private, ..Default::default() });
}

fn toggle_fullscreen(b: &B) {
    let ui = b.borrow().ui.clone();
    if ui.win.is_fullscreen() {
        ui.win.unfullscreen();
    } else {
        ui.win.fullscreen();
    }
}

/// A short message in the bar under the toolbar.
fn toast(b: &B, text: &str) {
    let ui = b.borrow().ui.clone();
    ui.upd_label.set_text(text);
    ui.upd_go.set_visible(false);
    ui.upd_rev.set_reveal_child(true);
    let r = ui.upd_rev.clone();
    let t = text.to_string();
    let l = ui.upd_label.clone();
    glib::timeout_add_local_once(Duration::from_secs(5), move || {
        if l.text() == t {
            r.set_reveal_child(false);
        }
    });
}

/// Save the visible part of the page as a PNG in the downloads folder.
fn screenshot(b: &B) {
    let Some(v) = active_view(b) else { return };
    let url = v.uri().map(|s| s.to_string()).unwrap_or_default();
    let b = b.clone();
    v.snapshot(webkit6::SnapshotRegion::Visible, webkit6::SnapshotOptions::NONE, None::<&gio::Cancellable>, move |r| {
        let Ok(tex) = r else {
            toast(&b, "Couldn't capture the page.");
            return;
        };
        let dir = PathBuf::from(downloads_dir());
        let _ = std::fs::create_dir_all(&dir);
        let name = format!("screenshot-{}.png", now_ms());
        let path = dir.join(&name);
        if tex.save_to_png(&path).is_err() {
            toast(&b, "Couldn't save the screenshot.");
            return;
        }
        let id = {
            let mut br = b.borrow_mut();
            br.dl_next += 1;
            br.dl_next
        };
        b.borrow_mut().downloads.push(json!({"id": id, "name": name, "url": url, "total": 0, "received": 0, "state": "completed", "path": path.to_string_lossy(), "started": now_ms()}));
        toast(&b, &format!("Screenshot saved to {}", path.display()));
        push(&b);
    });
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Show the page's HTML in a new tab.
fn view_source(b: &B) {
    let Some(v) = active_view(b) else { return };
    let url = v.uri().map(|s| s.to_string()).unwrap_or_default();
    let Some(res) = v.main_resource() else { return };
    let b = b.clone();
    res.data(None::<&gio::Cancellable>, move |r| {
        let Ok(bytes) = r else { return };
        let text = String::from_utf8_lossy(&bytes).to_string();
        let html = format!(
            "<!doctype html><meta charset=utf-8><title>Source of {u}</title><style>body{{margin:0;background:#1b1e24;color:#d8dee9}}pre{{margin:0;padding:14px 18px;font:13px/1.45 monospace;white-space:pre-wrap;word-break:break-all}}</style><pre>{src}</pre>",
            u = html_escape(&url),
            src = html_escape(&text)
        );
        let nv = open_tab(&b, NewTab { url: Some("about:blank"), ..Default::default() });
        nv.load_html(&html, None);
        let id = b.borrow().tabs.iter().find(|t| t.view == nv).map(|t| t.id);
        if let Some(id) = id {
            with_tab(&b, id, |t| t.custom = Some(format!("Source: {}", host_of(&url))));
        }
        push(&b);
    });
}

/// A downloaded program (an AppImage, a .run installer or any Linux executable): downloads are saved without
/// the "run" permission, so xdg-open refused them ("no permission"). Ask once, then make it runnable and start it.
fn is_program(p: &std::path::Path) -> bool {
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name.ends_with(".appimage") || name.ends_with(".run") {
        return true;
    }
    let mut head = [0u8; 4];
    std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && &head == b"\x7fELF"
}

fn open_download(b: &B, p: &std::path::Path, url: &str) {
    if !p.exists() {
        toast(b, "The file is no longer there");
        return;
    }
    if !is_program(p) {
        let _ = crate::log::cmd("xdg-open").arg(p).spawn();
        return;
    }
    let win = b.borrow().ui.win.clone();
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let from = host_of(url);
    let d = gtk::AlertDialog::builder()
        .message(format!("Run {name}?"))
        .detail(format!(
            "This is a program{}. It will be made runnable (like chmod +x) and started. Only run programs you trust.",
            if from.is_empty() { String::new() } else { format!(" downloaded from {from}") }
        ))
        .buttons(["Cancel", "Run"])
        .cancel_button(0)
        .default_button(1)
        .build();
    let (b, p) = (b.clone(), p.to_path_buf());
    d.choose(Some(&win), None::<&gio::Cancellable>, move |r| {
        if r != Ok(1) {
            return;
        }
        if let Err(e) = run_program(&p) {
            toast(&b, &format!("Could not start {}: {e}", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
        }
    });
}

fn run_program(p: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(p)?.permissions().mode();
    if mode & 0o100 == 0 {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode | ((mode & 0o444) >> 2) | 0o100))?;
    }
    let mut c = crate::log::cmd(p);
    if let Some(dir) = p.parent() {
        c.current_dir(dir);
    }
    // our own AppImage's variables would confuse another AppImage
    for k in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        c.env_remove(k);
    }
    c.spawn().map(|_| ())
}

/// Links to other programs (mailto:, magnet:, steam: ...) ask first, then open in the desktop's handler.
fn external_link(b: &B, uri: &str) {
    let win = b.borrow().ui.win.clone();
    let scheme = uri.split(':').next().unwrap_or("").to_string();
    // torrents go straight to the torrent app, as in other browsers
    if scheme.eq_ignore_ascii_case("magnet") {
        open_magnet(b, uri);
        return;
    }
    let d = gtk::AlertDialog::builder()
        .message(format!("Open this {scheme}: link in another app?"))
        .detail(uri.chars().take(200).collect::<String>())
        .buttons(["Cancel", "Open"])
        .cancel_button(0)
        .default_button(1)
        .build();
    let uri = uri.to_string();
    d.choose(Some(&win), None::<&gio::Cancellable>, move |r| {
        if r == Ok(1) {
            let _ = crate::log::cmd("xdg-open").arg(&uri).spawn();
        }
    });
}

/// The desktop's magnet: handler (any torrent app that registered x-scheme-handler/magnet, Flatpaks too),
/// else a known torrent program on the PATH.
fn open_magnet(b: &B, uri: &str) {
    if let Some(app) = gio::AppInfo::default_for_uri_scheme("magnet") {
        let own = app.id().is_some_and(|id| id.contains("mbrowser"));
        if !own && app.launch_uris(&[uri], None::<&gio::AppLaunchContext>).is_ok() {
            return;
        }
    }
    for prog in ["qbittorrent", "transmission-gtk", "transmission-qt", "fragments", "deluge-gtk", "deluge", "ktorrent", "biglybt", "tixati"] {
        if let Some(path) = glib::find_program_in_path(prog) {
            if crate::log::cmd(path).arg(uri).spawn().is_ok() {
                return;
            }
        }
    }
    toast(b, "No torrent app found for magnet links (install qBittorrent, Transmission, Fragments or Deluge)");
}

const INTERNAL_SCHEMES: &[&str] = &["http", "https", "my", "about", "data", "blob", "file", "javascript", "ws", "wss"];

fn rename_tab(b: &B, id: u32) {
    let Some((root, cur)) = b.borrow().tabs.iter().find(|t| t.id == id).map(|t| (t.w.root.clone(), t.custom.clone().unwrap_or_else(|| t.title.clone()))) else { return };
    let pop = gtk::Popover::new();
    let e = gtk::Entry::new();
    e.set_text(&cur);
    e.set_placeholder_text(Some("Tab name (empty = page title)"));
    e.set_width_chars(28);
    pop.set_child(Some(&e));
    pop.set_parent(&root);
    {
        let b = b.clone();
        let p = pop.clone();
        e.connect_activate(move |e| {
            let n: String = e.text().trim().chars().take(80).collect();
            with_tab(&b, id, |t| t.custom = if n.is_empty() { None } else { Some(n) });
            push(&b);
            schedule_save(&b);
            p.popdown();
        });
    }
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    pop.popup();
    e.grab_focus();
}

fn print(b: &B) {
    let (v, win) = (active_view(b), b.borrow().ui.win.clone());
    if let Some(v) = v {
        let op = webkit6::PrintOperation::new(&v);
        op.run_dialog(Some(&win));
    }
}

fn dev_tools(b: &B) {
    if let Some(i) = active_view(b).and_then(|v| v.inspector()) {
        i.show();
    }
}

// ---------------------------------------------------------------- address bar suggestions

fn matches(terms: &[String], fields: &[&str]) -> bool {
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
        add(json!({"kind":"search","text":q,"label":normalize(&br.settings, q),"detail":"Go to address","icon":"go"}), format!("q:{q}"), &mut out);
    } else if let Some((e, _, r)) = eng {
        add(json!({"kind":"search","text":q,"label":format!("Search {} for “{}”", e["name"].as_str().unwrap_or(""), r),"detail":e["name"],"icon":"search"}), format!("q:{q}"), &mut out);
    } else {
        let e = engine(&br.settings, None);
        add(json!({"kind":"search","text":q,"label":format!("Search for “{q}”"),"detail":e["name"],"icon":"search"}), format!("q:{q}"), &mut out);
    }
    for t in br.tabs.iter().filter(|t| t.id != br.active && matches(&terms, &[&t.title, &t.url])).take(3) {
        add(json!({"kind":"tab","id":t.id,"url":t.url,"label":if t.title.is_empty(){&t.url}else{&t.title},"detail":"Switch to tab","icon":"tab"}), t.url.clone(), &mut out);
    }
    for x in br.bookmarks.iter().filter(|x| data::live(x) && matches(&terms, &[x["title"].as_str().unwrap_or(""), x["url"].as_str().unwrap_or("")])).take(4) {
        let u = x["url"].as_str().unwrap_or("").to_string();
        let t = x["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(&u).to_string();
        add(json!({"kind":"url","url":u,"label":t,"detail":u,"icon":"star"}), u.clone(), &mut out);
    }
    let now = now_ms() as f64;
    let mut agg: std::collections::HashMap<String, (f64, String)> = std::collections::HashMap::new();
    for h in &br.history {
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
        add(json!({"kind":"url","url":u,"label":if t.is_empty(){u.clone()}else{t},"detail":u,"icon":"history","forgettable":true}), u.clone(), &mut out);
    }
    out.truncate(10);
    out
}

fn run_item(b: &B, it: &Value) {
    let ui = b.borrow().ui.clone();
    ui.sug_pop.popdown();
    {
        let mut br = b.borrow_mut();
        br.suggest.clear();
        br.sel = -1;
        br.url_dirty = false;
    }
    match it["kind"].as_str() {
        Some("tab") => {
            if let Some(id) = it["id"].as_u64() {
                switch_tab(b, id as u32);
            }
        }
        Some("url") => {
            if let (Some(u), Some(v)) = (it["url"].as_str(), active_view(b)) {
                v.load_uri(u);
                v.grab_focus();
            }
        }
        Some("search") => go(b, it["text"].as_str().unwrap_or("")),
        _ => {}
    }
    push(b);
}

fn update_suggestions(b: &B) {
    let ui = b.borrow().ui.clone();
    let text = ui.url.text().to_string();
    let items = suggest_items(&b.borrow(), &text);
    {
        let mut br = b.borrow_mut();
        br.suggest = items.clone();
        br.sel = -1;
        br.typed = text;
    }
    ui.sug_list.remove_all();
    if items.is_empty() {
        ui.sug_pop.popdown();
        return;
    }
    // roughly 8 px per character at the list's font size; the list is as wide as the address bar
    let chars = (ui.urlbox.width().max(300) / 8).max(30);
    let (cap_title, cap_detail) = (chars * 3 / 5, (chars * 2 / 5).min(48));
    for it in &items {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let icon = icons::icon(it["icon"].as_str().unwrap_or("globe"), 16);
        let title = gtk::Label::new(it["label"].as_str());
        title.set_xalign(0.0);
        title.set_ellipsize(pango::EllipsizeMode::End);
        title.set_hexpand(true);
        // an ellipsized label still asks for its whole text's width unless capped: long history entries made the list as wide as the screen
        title.set_width_chars(8);
        title.set_max_width_chars(cap_title);
        let detail = gtk::Label::new(it["detail"].as_str());
        detail.add_css_class("mb-dim");
        detail.set_ellipsize(pango::EllipsizeMode::Middle);
        detail.set_width_chars(4);
        detail.set_max_width_chars(cap_detail);
        row.append(&icon);
        row.append(&title);
        row.append(&detail);
        let r = gtk::ListBoxRow::new();
        r.set_child(Some(&row));
        r.set_focusable(false);
        ui.sug_list.append(&r);
    }
    ui.sug_pop.set_size_request(ui.urlbox.width().max(300), -1);
    if !ui.sug_pop.is_visible() {
        ui.sug_pop.popup();
    }
}

fn suggest_nav(b: &B, dir: i64) -> bool {
    let (ui, fill, sel) = {
        let mut br = b.borrow_mut();
        if br.suggest.is_empty() || !br.ui.sug_pop.is_visible() {
            return false;
        }
        let n = br.suggest.len() as i64;
        let mut sel = br.sel + dir;
        if sel >= n {
            sel = -1;
        }
        if sel < -1 {
            sel = n - 1;
        }
        br.sel = sel;
        let fill = if sel >= 0 {
            let it = &br.suggest[sel as usize];
            if it["kind"] == "search" { it["text"].as_str().unwrap_or("").to_string() } else { it["url"].as_str().unwrap_or("").to_string() }
        } else {
            br.typed.clone()
        };
        (br.ui.clone(), fill, sel)
    };
    if sel >= 0 {
        ui.sug_list.select_row(ui.sug_list.row_at_index(sel as i32).as_ref());
    } else {
        ui.sug_list.unselect_all();
    }
    set_url_text(b, &ui, &fill);
    ui.url.set_position(-1);
    true
}

// ---------------------------------------------------------------- find in page

fn open_find(b: &B) {
    let ui = b.borrow().ui.clone();
    ui.find_rev.set_visible(true);
    ui.find_rev.set_reveal_child(true);
    ui.find_entry.grab_focus();
    let t = ui.find_entry.text().to_string();
    if !t.is_empty() {
        do_find(b, &t);
    }
}

fn close_find(b: &B, refocus: bool) {
    let ui = b.borrow().ui.clone();
    ui.find_rev.set_reveal_child(false);
    ui.find_count.set_text("");
    if let Some(v) = active_view(b) {
        if let Some(fc) = v.find_controller() {
            fc.search_finish();
        }
        if refocus {
            v.grab_focus();
        }
    }
}

const FIND_OPTS: u32 = 1 | 16; // case-insensitive, wrap around

fn do_find(b: &B, text: &str) {
    let ui = b.borrow().ui.clone();
    if let Some(fc) = active_view(b).and_then(|v| v.find_controller()) {
        if text.is_empty() {
            fc.search_finish();
            ui.find_count.set_text("");
        } else {
            fc.search(text, FIND_OPTS, 1000);
            fc.count_matches(text, FIND_OPTS, 1000);
        }
    }
}

fn find_step(b: &B, forward: bool) {
    if let Some(fc) = active_view(b).and_then(|v| v.find_controller()) {
        if forward {
            fc.search_next();
        } else {
            fc.search_previous();
        }
    }
}

// ---------------------------------------------------------------- bookmark popup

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

fn open_bookmark_popup(b: &B) {
    let (ui, url, title, existed, folder, folders) = {
        let br = b.borrow();
        let Some(t) = br.tabs.iter().find(|t| t.id == br.active) else { return };
        if !is_web(&t.url) {
            return;
        }
        let ex = br.bookmarks.iter().find(|x| x["url"].as_str() == Some(t.url.as_str()) && data::live(x));
        let folders: Vec<String> = data::all_folder_paths(&br).into_iter().filter(|f| !f.is_empty()).collect();
        (
            br.ui.clone(),
            t.url.clone(),
            ex.and_then(|x| x["title"].as_str().map(|s| s.to_string())).unwrap_or_else(|| t.title.clone()),
            ex.is_some(),
            ex.and_then(|x| x["folder"].as_str()).unwrap_or("").to_string(),
            folders,
        )
    };
    if ui.bm_pop.is_visible() {
        ui.bm_pop.popdown();
        return;
    }
    if !existed {
        bookmark_add_or_update(b, &url, &title, "");
        data::touch(b);
    }
    ui.bm_head.set_text(if existed { "Edit bookmark" } else { "Bookmark added" });
    ui.bm_title.set_text(&title);
    ui.bm_new.set_text("");
    let n = ui.bm_folders.n_items();
    let mut list: Vec<&str> = vec!["No folder"];
    list.extend(folders.iter().map(|s| s.as_str()));
    ui.bm_folders.splice(0, n, &list);
    let sel = folders.iter().position(|f| *f == folder).map(|i| i + 1).unwrap_or(0);
    ui.bm_folder.set_selected(sel as u32);
    ui.bm_pop.popup();
    ui.bm_title.grab_focus();
}

fn bookmark_popup_done(b: &B) {
    let ui = b.borrow().ui.clone();
    let url = b.borrow().tabs.iter().find(|t| t.id == b.borrow().active).map(|t| t.url.clone()).unwrap_or_default();
    if is_web(&url) {
        let newf = ui.bm_new.text().trim().to_string();
        let folder = if !newf.is_empty() {
            newf
        } else {
            let i = ui.bm_folder.selected();
            if i == 0 || i == gtk::INVALID_LIST_POSITION { String::new() } else { ui.bm_folders.string(i).map(|s| s.to_string()).unwrap_or_default() }
        };
        bookmark_add_or_update(b, &url, ui.bm_title.text().trim(), &folder);
        if !folder.is_empty() && !b.borrow().x.folders.contains(&folder) {
            b.borrow_mut().x.folders.push(folder);
        }
        data::touch(b);
    }
    ui.bm_pop.popdown();
}

// ---------------------------------------------------------------- IPC from the internal pages

fn arg_str(a: &[Value], i: usize) -> String {
    a.get(i).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn view_for(b: &B, src: &str) -> Option<WebView> {
    let br = b.borrow();
    src.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok()).and_then(|id| br.tabs.iter().find(|t| t.id == id).map(|t| t.view.clone()))
}

/// Web pages can reach the message handler too, so only the reader-view answers are taken from them;
/// everything else must come from one of the browser's own my:// pages.
fn ipc(b: &B, tab: u32, text: &str) {
    let Ok(m) = serde_json::from_str::<Value>(text) else { return };
    let ch = m["ch"].as_str().unwrap_or("").to_string();
    let args: Vec<Value> = m["a"].as_array().cloned().unwrap_or_default();
    let src = format!("tab:{tab}");
    let internal = b.borrow().tabs.iter().find(|t| t.id == tab).is_some_and(|t| t.url.starts_with("my://"));
    if !internal && !ch.starts_with("reader:") {
        return;
    }
    if m["k"] == "i" {
        let id = m["id"].as_u64().unwrap_or(0);
        if sync::async_invoke(b, &ch, &args, &src, id) || wizard::async_invoke(b, &ch, &args, &src, id) || addprofile::async_invoke(b, &ch, &args, &src, id) || vault::async_invoke(b, &ch, &args, &src, id) || wallpaper::async_invoke(b, &ch, &args, &src, id) || homenet::async_invoke(b, &ch, &args, &src, id) {
            return;
        }
        if ch == "app:update-info" {
            update::update_info(b, &src, id);
            return;
        }
        if ch == "folder:pick" {
            pick_folder(b, src, id);
            return;
        }
        let r = invoke(b, &ch, &args);
        if ch == "profiles:update" && arg_str(&args, 0) == extra::profile_id() && r["ok"].as_bool().unwrap_or(false) {
            // this profile's colour and picture travel with the synced settings (profileMeta), as in Electron
            let o = args.get(1).cloned().unwrap_or(json!({}));
            let p = extra::profile_info(&extra::profile_id());
            if o.get("color").is_some() {
                data::apply_setting(b, "profileMeta.color", p["color"].clone());
            }
            if o.get("avatar").is_some() {
                data::apply_setting(b, "profileMeta.avatar", json!(p["avatar"].as_str().unwrap_or("")));
            }
        }
        if ch.starts_with("profiles:") {
            refresh_profile(b);
        }
        if let Some(v) = view_for(b, &src) {
            v.run_js(&format!("window.__res({id},{});", r));
        }
    } else if !extra::send(b, &ch, &args, &src) {
        send(b, &ch, &args);
    }
}

fn pick_folder(b: &B, src: String, id: u64) {
    let win = b.borrow().ui.win.clone();
    let d = gtk::FileDialog::new();
    d.set_title("Choose a folder");
    let b = b.clone();
    d.select_folder(Some(&win), None::<&gio::Cancellable>, move |r| {
        let v = match r.ok().and_then(|f| f.path()) {
            Some(p) => json!({"path": p.to_string_lossy()}),
            None => json!({"canceled": true}),
        };
        if let Some(view) = view_for(&b, &src) {
            view.run_js(&format!("window.__res({id},{v});"));
        }
    });
}

fn send(b: &B, ch: &str, a: &[Value]) {
    match ch {
        "addprofile:close" => {
            let id = b.borrow().tabs.iter().find(|t| t.url.starts_with("my://addprofile")).map(|t| t.id);
            if let Some(id) = id {
                close_tab(b, id);
            }
        }
        "tab:new" => {
            let u = arg_str(a, 0);
            new_tab(b, if u.is_empty() { None } else { Some(&u) }, false, false);
        }
        // speed dial / bookmarks: open in a new tab, a background tab (middle-click), or here
        "panel:open" => {
            let (u, mode) = (arg_str(a, 0), arg_str(a, 1));
            if !(is_web(&u) || u.starts_with("my://")) {
                return;
            }
            let (act, private) = {
                let br = b.borrow();
                (br.active, br.tabs.iter().find(|t| t.id == br.active).is_some_and(|t| t.private))
            };
            match mode.as_str() {
                "tab" | "background" => {
                    open_tab(b, NewTab { url: Some(&u), private, background: mode == "background", opener: Some(act), ..Default::default() });
                }
                _ => go(b, &u),
            }
        }
        "tab:new-private" => {
            new_tab(b, None, true, false);
        }
        "nav:go" => go(b, &arg_str(a, 0)),
        "nav:back" => {
            if let Some(v) = active_view(b) {
                v.go_back();
            }
        }
        "nav:forward" => {
            if let Some(v) = active_view(b) {
                v.go_forward();
            }
        }
        "zoom:ctrl-wheel" => {
            let up = a.first().and_then(|v| v.as_f64()).unwrap_or(0.0) < 0.0;
            zoom(b, if up { 1 } else { -1 });
        }
        "win:close" => {
            save_all(&b.borrow());
            quit();
        }
        _ => {}
    }
}

fn invoke(b: &B, ch: &str, a: &[Value]) -> Value {
    if let Some(v) = wizard::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = addprofile::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = vault::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = lock::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = wallpaper::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = homenet::invoke(b, ch, a) {
        return v;
    }
    if let Some(v) = data::invoke(b, ch, a) {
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
        "downloads:list" => Value::Array(b.borrow().downloads.clone()),
        "downloads:dir" => json!(downloads_dir()),
        "downloads:action" => {
            let id = a.first().and_then(|v| v.as_u64()).unwrap_or(0);
            let act = arg_str(a, 1);
            let (path, url) = {
                let br = b.borrow();
                let d = br.downloads.iter().find(|d| d["id"].as_u64() == Some(id));
                (d.and_then(|d| d["path"].as_str().map(|s| s.to_string())), d.and_then(|d| d["url"].as_str().map(|s| s.to_string())).unwrap_or_default())
            };
            let clip = || b.borrow().ui.win.clipboard();
            match act.as_str() {
                "open" => {
                    if let Some(p) = path {
                        open_download(b, &PathBuf::from(&p), &url);
                    }
                }
                "show" => {
                    if let Some(p) = path {
                        let target = PathBuf::from(&p).parent().map(|x| x.to_path_buf()).unwrap_or_default();
                        let _ = crate::log::cmd("xdg-open").arg(target).spawn();
                    }
                }
                "copyUrl" => clip().set_text(&url),
                "copyPath" => clip().set_text(&path.unwrap_or_default()),
                "cancel" => {
                    let d = b.borrow().x.dl_objs.iter().find(|(i, _)| *i == id).map(|(_, d)| d.clone());
                    if let Some(d) = d {
                        d.cancel();
                    }
                }
                "restart" => {
                    if is_web(&url) {
                        let ns = b.borrow().ns.clone();
                        b.borrow_mut().downloads.retain(|d| d["id"].as_u64() != Some(id));
                        ns.download_uri(&url);
                    }
                }
                // the toolbar button disappears once the list is empty
                "remove" => b.borrow_mut().downloads.retain(|d| d["id"].as_u64() != Some(id) || d["state"] == "progressing"),
                "removeAll" => b.borrow_mut().downloads.retain(|d| d["state"] == "progressing" || d["state"] == "paused"),
                _ => {}
            }
            push(b);
            json!(true)
        }
        "app:versions" => json!({
            "app": "rust-gtk4", "version": env!("CARGO_PKG_VERSION"), "build": update::build(),
            "gtk": format!("{}.{}.{}", gtk::major_version(), gtk::minor_version(), gtk::micro_version()),
            "webkit": format!("{}.{}.{}", webkit6::functions::major_version(), webkit6::functions::minor_version(), webkit6::functions::micro_version()),
            "appimage": std::env::var("APPIMAGE").is_ok(),
            "data": b.borrow().data.to_string_lossy(),
        }),
        "app:build-number" => json!(update::build()),
        // this build's own list of changes (the Electron one is assets/changelog.json)
        "app:changelog" => serde_json::from_str(include_str!("../changelog.json")).unwrap_or(json!([])),
        "panel:state" => json!({"open": false}),
        "extensions:list" => json!([]),
        _ => Value::Null,
    }
}

fn downloads_dir() -> String {
    std::env::var("XDG_DOWNLOAD_DIR").unwrap_or_else(|_| format!("{}/Downloads", std::env::var("HOME").unwrap_or_else(|_| ".".into())))
}

// ---------------------------------------------------------------- downloads

fn hook_downloads(ns: &NetworkSession, b: &B) {
    let b = b.clone();
    ns.connect_download_started(move |_, dl| {
        let id = {
            let mut br = b.borrow_mut();
            br.dl_next += 1;
            br.dl_next
        };
        let url = dl.request().and_then(|r| r.uri()).map(|s| s.to_string()).unwrap_or_default();
        b.borrow_mut().x.dl_objs.push((id, dl.clone()));
        {
            let b = b.clone();
            dl.connect_decide_destination(move |d, name| {
                // no name from the server: take the last part of the address
                let fallback = d.request().and_then(|r| r.uri()).map(|u| u.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "download".into());
                let name = if name.trim().is_empty() { fallback.as_str() } else { name };
                let (ask, set_dir) = {
                    let br = b.borrow();
                    (s_bool(&br.settings, "downloads.askWhere", false), s_str(&br.settings, "downloads.directory"))
                };
                let dir = if set_dir.is_empty() { downloads_dir() } else { set_dir };
                // the download waits until a destination is set
                let begin = {
                    let (b, url) = (b.clone(), url.clone());
                    move |d: &webkit6::Download, path: PathBuf| {
                        d.set_destination(&path.to_string_lossy());
                        log::log(&format!("download {id} started {url} -> {}", path.display()));
                        b.borrow_mut().downloads.push(json!({"id": id, "name": path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), "url": url, "total": 0, "received": 0, "state": "progressing", "path": path.to_string_lossy(), "started": now_ms()}));
                        push(&b);
                        // after the button has appeared: fly a dot from the page to it
                        let b2 = b.clone();
                        glib::timeout_add_local_once(Duration::from_millis(80), move || whoosh(&b2));
                    }
                };
                if ask {
                    // Settings > Downloads > Ask where to save each file
                    let win = b.borrow().ui.win.clone();
                    let fd = gtk::FileDialog::new();
                    fd.set_title("Save file");
                    fd.set_initial_name(Some(name));
                    let _ = std::fs::create_dir_all(&dir);
                    fd.set_initial_folder(Some(&gio::File::for_path(&dir)));
                    let d2 = d.clone();
                    fd.save(Some(&win), None::<&gio::Cancellable>, move |r| match r.ok().and_then(|f| f.path()) {
                        Some(p) => begin(&d2, p),
                        None => d2.cancel(),
                    });
                    return true;
                }
                let _ = std::fs::create_dir_all(&dir);
                let mut path = PathBuf::from(&dir).join(name);
                let mut n = 1;
                while path.exists() {
                    let (stem, ext) = match name.rsplit_once('.') {
                        Some((s, e)) => (s.to_string(), format!(".{e}")),
                        None => (name.to_string(), String::new()),
                    };
                    path = PathBuf::from(&dir).join(format!("{stem} ({n}){ext}"));
                    n += 1;
                }
                begin(d, path);
                true
            });
        }
        {
            let b = b.clone();
            dl.connect_received_data(move |d, _| {
                let rec = d.received_data_length();
                let total = d.response().map(|r| r.content_length()).unwrap_or(0);
                for x in b.borrow_mut().downloads.iter_mut().filter(|x| x["id"].as_u64() == Some(id)) {
                    x["received"] = json!(rec);
                    x["total"] = json!(total);
                }
                push(&b);
            });
        }
        {
            let b = b.clone();
            dl.connect_finished(move |_| {
                b.borrow_mut().x.dl_objs.retain(|(i, _)| *i != id);
                log::log(&format!("download {id} finished"));
                for x in b.borrow_mut().downloads.iter_mut().filter(|x| x["id"].as_u64() == Some(id) && x["state"] == "progressing") {
                    x["state"] = json!("completed");
                }
                push(&b);
            });
        }
        {
            let b = b.clone();
            dl.connect_failed(move |_, e| {
                b.borrow_mut().x.dl_objs.retain(|(i, _)| *i != id);
                log::log(&format!("download {id} failed: {e}"));
                for x in b.borrow_mut().downloads.iter_mut().filter(|x| x["id"].as_u64() == Some(id)) {
                    x["state"] = json!("cancelled");
                }
                push(&b);
            });
        }
    });
}

// ---------------------------------------------------------------- building the window

fn build_ui(root: &std::path::Path) -> Ui {
    let win = gtk::Window::new();
    win.set_default_size(1280, 820);
    win.set_title(Some("mbrowser"));
    win.set_icon_name(Some("mbrowser-gtk4"));
    win.add_css_class("mb");

    // title bar: tabs + window buttons (drag the empty space to move the window)
    let strip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    strip.add_css_class("mb-strip");
    let strip_scroll = gtk::ScrolledWindow::new();
    strip_scroll.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
    strip_scroll.set_hexpand(false);
    strip_scroll.set_propagate_natural_width(true);
    strip_scroll.set_child(Some(&strip));
    let plus = icon_button("plus", "New tab (Ctrl+T)");
    plus.add_css_class("mb-plus");
    // main menu: the mbrowser logo at the left of the tab strip, like the Electron version
    let menu = gtk::Button::new();
    let logo = gtk::Image::from_file(root.join("assets/icon.png"));
    logo.set_pixel_size(18);
    menu.set_child(Some(&logo));
    menu.add_css_class("flat");
    menu.add_css_class("mb-logo");
    menu.set_tooltip_text(Some("Menu"));
    menu.set_valign(gtk::Align::Center);
    // window buttons drawn by us so they show with every theme
    let mini = icon_button("win-min", "Minimise");
    let maxi = icon_button("win-max", "Maximise");
    let closew = icon_button("win-close", "Close");
    let winbtns = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    for (b, c) in [(&mini, "mb-win"), (&maxi, "mb-win"), (&closew, "mb-winclose")] {
        b.add_css_class("mb-win");
        b.add_css_class(c);
        b.set_valign(gtk::Align::Start);
        winbtns.append(b);
    }
    {
        let w = win.clone();
        mini.connect_clicked(move |_| w.minimize());
    }
    {
        let w = win.clone();
        maxi.connect_clicked(move |_| if w.is_maximized() { w.unmaximize() } else { w.maximize() });
    }
    {
        let w = win.clone();
        closew.connect_clicked(move |_| w.close());
    }
    // only the empty space after the tabs moves the window (double-click maximises), so dragging a tab
    // reorders tabs instead of moving the window
    let drag_area = gtk::WindowHandle::new();
    drag_area.set_hexpand(true);
    drag_area.set_size_request(48, -1);
    drag_area.set_child(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    // All Tabs / Recently closed
    let tl_btn = icon_button("down", "All tabs and recently closed (Ctrl+Shift+A)");
    tl_btn.add_css_class("mb-plus");
    tl_btn.add_css_class("mb-tlbtn");
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("mb-titlebar");
    bar.append(&menu);
    bar.append(&strip_scroll);
    bar.append(&drag_area);
    bar.append(&tl_btn);
    bar.append(&winbtns);
    win.set_titlebar(Some(&bar));

    // toolbar
    let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    toolbar.add_css_class("mb-toolbar");
    let back = icon_button("back", "Back (Alt+Left)");
    let fwd = icon_button("forward", "Forward (Alt+Right)");
    let reload = icon_button("reload", "Reload (Ctrl+R)");
    let home = icon_button("home", "Home");
    let shield = icon_button("shield-on", "Tracker blocker");
    let star = icon_button("star", "Bookmark this page (Ctrl+D)");
    let dl = icon_button("download", "Downloads");
    {
        // a progress ring round the icon while something downloads
        let ic = dl.child().unwrap();
        dl.set_child(None::<&gtk::Widget>);
        let ov = gtk::Overlay::new();
        ov.set_child(Some(&ic));
        let ring = gtk::DrawingArea::new();
        ring.add_css_class("mb-dlring");
        ring.set_can_target(false);
        ring.set_size_request(26, 26);
        ring.set_halign(gtk::Align::Center);
        ring.set_valign(gtk::Align::Center);
        ring.set_visible(false);
        ring.set_draw_func(draw_dl_ring);
        ring.add_tick_callback(|w, _| {
            if w.widget_name() == "indet" {
                w.queue_draw();
            }
            glib::ControlFlow::Continue
        });
        ov.add_overlay(&ring);
        dl.set_child(Some(&ov));
        dl.set_visible(false);
    }
    let profile = gtk::Button::with_label("D");
    profile.add_css_class("flat");
    profile.add_css_class("mb-avatar");
    profile.set_valign(gtk::Align::Center);
    let reader = icon_button("reader", "Reader view (Ctrl+Alt+R)");
    reader.set_visible(false);
    let url = gtk::Entry::new();
    url.set_hexpand(true);
    url.set_has_frame(false);
    url.add_css_class("mb-url-entry");
    url.set_placeholder_text(Some("Search or enter address"));
    url.set_input_purpose(gtk::InputPurpose::Url);
    let sec = icons::icon("search", 15);
    sec.set_can_target(true);
    let urlbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    urlbox.add_css_class("mb-url");
    urlbox.set_hexpand(true);
    // search engine for what is typed here (click to pick another)
    let eng = gtk::Button::with_label("D");
    eng.add_css_class("flat");
    eng.add_css_class("mb-eng");
    eng.set_valign(gtk::Align::Center);
    // only while typing in the address bar, as in the Electron build; clicking it keeps the cursor there
    eng.set_visible(false);
    eng.set_focus_on_click(false);
    urlbox.append(&sec);
    urlbox.append(&eng);
    urlbox.append(&url);
    // page buttons at the right end of the address bar: reader view, saved passwords
    reader.add_css_class("mb-inurl");
    urlbox.append(&reader);
    let key = icon_button("key", "Passwords");
    key.add_css_class("mb-inurl");
    key.set_widget_name("url-key");
    urlbox.append(&key);
    // page loading fills the address bar from the left
    let url_prog = gtk::DrawingArea::new();
    url_prog.add_css_class("mb-urlprog");
    url_prog.set_can_target(false);
    url_prog.set_visible(false);
    url_prog.set_draw_func(draw_url_progress);
    let urlwrap = gtk::Overlay::new();
    urlwrap.set_hexpand(true);
    urlwrap.set_child(Some(&urlbox));
    urlwrap.add_overlay(&url_prog);

    // suggestions under the address bar (does not take the keyboard away from it)
    let sug_list = gtk::ListBox::new();
    sug_list.add_css_class("mb-sug");
    sug_list.set_selection_mode(gtk::SelectionMode::Single);
    sug_list.set_activate_on_single_click(true);
    sug_list.set_focusable(false);
    let sug_pop = gtk::Popover::new();
    sug_pop.set_child(Some(&sug_list));
    sug_pop.set_autohide(false);
    sug_pop.set_has_arrow(false);
    sug_pop.set_focusable(false);
    sug_pop.set_can_focus(false);
    sug_pop.set_position(gtk::PositionType::Bottom);
    sug_pop.set_parent(&urlbox);

    // bookmark popup
    let bm_head = gtk::Label::new(Some("Bookmark added"));
    bm_head.add_css_class("heading");
    bm_head.set_xalign(0.0);
    let bm_title = gtk::Entry::new();
    bm_title.set_width_chars(30);
    let bm_folders = gtk::StringList::new(&["No folder"]);
    let bm_folder = gtk::DropDown::new(Some(bm_folders.clone()), None::<gtk::Expression>);
    let bm_new = gtk::Entry::new();
    bm_new.set_placeholder_text(Some("…or a new folder"));
    let bm_remove = gtk::Button::with_label("Remove");
    let bm_done = gtk::Button::with_label("Done");
    bm_done.add_css_class("suggested-action");
    let bm_btns = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bm_btns.set_halign(gtk::Align::End);
    bm_btns.append(&bm_remove);
    bm_btns.append(&bm_done);
    let bm_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    bm_box.set_margin_start(6);
    bm_box.set_margin_end(6);
    bm_box.set_margin_top(6);
    bm_box.set_margin_bottom(6);
    let lbl = |t: &str| {
        let l = gtk::Label::new(Some(t));
        l.set_xalign(0.0);
        l.add_css_class("dim-label");
        l
    };
    bm_box.append(&bm_head);
    bm_box.append(&lbl("Name"));
    bm_box.append(&bm_title);
    bm_box.append(&lbl("Folder"));
    bm_box.append(&bm_folder);
    bm_box.append(&bm_new);
    bm_box.append(&bm_btns);
    let bm_pop = gtk::Popover::new();
    bm_pop.set_child(Some(&bm_box));
    bm_pop.set_parent(&star);
    bm_remove.set_widget_name("bm-remove");
    bm_done.set_widget_name("bm-done");

    // content: pages, with the progress line, hover link and find bar on top
    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    let progress = gtk::ProgressBar::new();
    progress.add_css_class("mb-progress");
    progress.set_valign(gtk::Align::Start);
    progress.set_can_target(false);
    progress.set_visible(false);
    let hover = gtk::Label::new(None);
    hover.add_css_class("mb-hover");
    hover.set_halign(gtk::Align::Start);
    hover.set_valign(gtk::Align::End);
    hover.set_ellipsize(pango::EllipsizeMode::Middle);
    hover.set_max_width_chars(90);
    hover.set_can_target(false);
    hover.set_visible(false);
    let find_entry = gtk::SearchEntry::new();
    find_entry.set_placeholder_text(Some("Find in page"));
    find_entry.set_width_chars(24);
    let find_count = gtk::Label::new(None);
    find_count.add_css_class("dim-label");
    let find_prev = icon_button("up", "Previous (Shift+Enter)");
    let find_next = icon_button("down", "Next (Enter)");
    let find_close = icon_button("x", "Close (Esc)");
    let find_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    find_box.add_css_class("mb-find");
    find_box.append(&find_entry);
    find_box.append(&find_count);
    find_box.append(&find_prev);
    find_box.append(&find_next);
    find_box.append(&find_close);
    let find_rev = gtk::Revealer::new();
    find_rev.set_transition_type(gtk::RevealerTransitionType::SlideDown);
    find_rev.set_child(Some(&find_box));
    find_rev.set_halign(gtk::Align::End);
    find_rev.set_valign(gtk::Align::Start);
    find_prev.set_widget_name("find-prev");
    find_next.set_widget_name("find-next");
    find_close.set_widget_name("find-close");
    // shown over the page only while a tab is dragged: drop left or right to split, in the middle to tear off
    let drop_zone = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    drop_zone.add_css_class("mb-dropzone");
    drop_zone.set_homogeneous(false);
    for (name, text, expand) in [("left", "Split left", false), ("mid", "New window", true), ("right", "Split right", false)] {
        let z = gtk::Box::new(gtk::Orientation::Vertical, 0);
        z.set_widget_name(name);
        z.set_hexpand(expand);
        if !expand {
            z.set_size_request(220, -1);
        }
        let l = gtk::Label::new(Some(text));
        l.set_vexpand(true);
        z.append(&l);
        drop_zone.append(&z);
    }
    drop_zone.set_visible(false);
    let over = gtk::Overlay::new();
    over.add_css_class("mb-content");
    over.set_child(Some(&stack));
    over.add_overlay(&progress);
    over.add_overlay(&hover);
    over.add_overlay(&find_rev);
    over.add_overlay(&drop_zone);

    // update bar under the toolbar
    let upd_label = gtk::Label::new(None);
    upd_label.set_xalign(0.0);
    upd_label.set_hexpand(true);
    upd_label.set_wrap(true);
    let upd_go = gtk::Button::with_label("Update and restart");
    upd_go.add_css_class("suggested-action");
    let upd_later = icon_button("x", "Close");
    let upd_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    upd_box.add_css_class("mb-update");
    upd_box.append(&upd_label);
    upd_box.append(&upd_go);
    upd_box.append(&upd_later);
    let upd_rev = gtk::Revealer::new();
    upd_rev.set_child(Some(&upd_box));
    upd_rev.set_transition_type(gtk::RevealerTransitionType::SlideDown);

    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    column.append(&toolbar);
    column.append(&upd_rev);
    column.append(&over.clone());

    // status bar (appearance.statusBar): settings, link under the mouse / loading, downloads, zoom, tabs, clock
    let status = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    status.add_css_class("mb-status");
    let st_cog = icon_button("settings", "Settings");
    let st_lock = icon_button("lock", "Lock profile (Ctrl+Shift+L)");
    let st_text = gtk::Label::new(None);
    st_text.set_hexpand(true);
    st_text.set_xalign(0.0);
    st_text.set_ellipsize(pango::EllipsizeMode::Middle);
    let st_dl = gtk::Button::with_label("");
    st_dl.add_css_class("flat");
    st_dl.add_css_class("mb-pill");
    st_dl.set_tooltip_text(Some("Downloads"));
    st_dl.set_visible(false);
    let st_zoom = gtk::Scale::with_range(gtk::Orientation::Horizontal, 30.0, 300.0, 10.0);
    st_zoom.set_draw_value(false);
    st_zoom.set_size_request(110, -1);
    st_zoom.set_tooltip_text(Some("Zoom (Ctrl+scroll on the page)"));
    let st_pct = gtk::Button::with_label("100%");
    st_pct.add_css_class("flat");
    st_pct.set_tooltip_text(Some("Reset zoom"));
    let st_tabs = gtk::Label::new(None);
    let st_time = gtk::Label::new(None);
    let st_home = gtk::Button::with_label("Home network: off");
    st_home.add_css_class("flat");
    st_home.add_css_class("mb-home");
    st_home.set_visible(false);
    // shortcuts like the start page's tabs, after a line that keeps them apart from the lock
    let st_sep = gtk::Separator::new(gtk::Orientation::Vertical);
    st_sep.add_css_class("mb-stsep");
    let st_links = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let st_hist = icon_button("sb-history", "History");
    let st_bm = icon_button("sb-bookmarks", "Bookmarks");
    let st_notes = icon_button("sb-notes", "Notes");
    let st_dash = icon_button("sb-dashboard", "Server dashboard");
    st_dash.set_visible(false);
    for w in [&st_hist, &st_bm, &st_notes, &st_dash] {
        st_links.append(w);
    }
    for w in [st_cog.upcast_ref::<gtk::Widget>(), st_lock.upcast_ref(), st_sep.upcast_ref(), st_links.upcast_ref(), st_text.upcast_ref(), st_home.upcast_ref(), st_dl.upcast_ref(), st_zoom.upcast_ref(), st_pct.upcast_ref(), st_tabs.upcast_ref(), st_time.upcast_ref()] {
        status.append(w);
    }
    {
        let t = st_time.clone();
        let tick = move || {
            let now = glib::DateTime::now_local().ok().and_then(|d| d.format("%a %e %b  %H:%M").ok()).map(|s| s.to_string()).unwrap_or_default();
            t.set_text(&now);
        };
        tick();
        let t2 = st_time.downgrade();
        glib::timeout_add_seconds_local(15, move || {
            if t2.upgrade().is_none() {
                return glib::ControlFlow::Break;
            }
            tick();
            glib::ControlFlow::Continue
        });
    }
    column.append(&status);
    // effects over the whole window (the download "whoosh")
    let fx = gtk::DrawingArea::new();
    fx.add_css_class("mb-fx");
    fx.set_can_target(false);
    fx.set_visible(false);
    let top = gtk::Overlay::new();
    top.set_child(Some(&column));
    top.add_overlay(&fx);
    win.set_child(Some(&top));


    Ui {
        win, strip, strip_scroll, plus, toolbar, back, fwd, reload, home, shield, star, dl, profile, reader, menu, maxi, urlbox, sec, url, eng, urlwrap, url_prog, stack, over, drop_zone, tl_btn, progress, status, st_cog, st_lock, st_home, st_dash, st_hist, st_bm, st_notes, drag_area, st_text, st_dl, st_zoom, st_pct, st_tabs, st_time, hover, sug_pop, sug_list,
        find_rev, find_entry, find_count, bm_pop, bm_head, bm_title, bm_folder, bm_folders, bm_new,
        upd_rev, upd_label, upd_go, upd_later,
    }
}

/// Find a button inside a widget tree by its widget name (used for the few buttons not kept in `Ui`).
fn named_button(root: &gtk::Widget, name: &str) -> Option<gtk::Button> {
    let mut c = root.first_child();
    while let Some(w) = c {
        if w.widget_name() == name {
            return w.downcast::<gtk::Button>().ok();
        }
        if let Some(found) = named_button(&w, name) {
            return Some(found);
        }
        c = w.next_sibling();
    }
    None
}

fn wire_ui(b: &B, wid: u32) {
    let Some(ui) = win_ui(&b.borrow(), wid) else { return };
    let c = || b.clone();

    // whichever window is used becomes the one menus, shortcuts and new tabs go to
    {
        let b = c();
        ui.win.connect_is_active_notify(move |w| {
            if w.is_active() {
                set_cur(&b, wid);
            }
        });
    }
    {
        let press = gtk::GestureClick::new();
        press.set_button(0);
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let b = c();
        press.connect_pressed(move |_, _, _, _| set_cur(&b, wid));
        ui.win.add_controller(press);
    }
    // right-click on the empty tab bar: new tab, reopen the last closed tab, all tabs
    {
        let rc = gtk::GestureClick::new();
        rc.set_button(gdk::BUTTON_SECONDARY);
        rc.set_propagation_phase(gtk::PropagationPhase::Capture);
        let b = c();
        let area = ui.drag_area.clone();
        rc.connect_pressed(move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            set_cur(&b, wid);
            let c = || b.clone();
            let mut items = vec![{ let b = c(); item("New tab\tCtrl+T", move || { new_tab(&b, None, false, false); }) }];
            items.push({ let b = c(); item("Reopen closed tab\tCtrl+Shift+T", move || reopen_closed(&b)) });
            items.push({ let b = c(); item("All tabs and recently closed\tCtrl+Shift+A", move || { let btn = b.borrow().ui.tl_btn.clone(); tablist::open(&b, &btn); }) });
            popup_menu(&area, Some((x, y)), items);
        });
        ui.drag_area.add_controller(rc);
    }
    // the mouse wheel over the tab strip switches tabs, wrapping round from the last to the first (tabs.wheelScrolls)
    {
        let sc = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let b = c();
        let acc = std::cell::Cell::new(0.0f64);
        sc.connect_scroll(move |_, dx, dy| {
            if !s_bool(&b.borrow().settings, "tabs.wheelScrolls", true) {
                return glib::Propagation::Proceed;
            }
            // touchpads send small steps: one tab per notch's worth
            let v = acc.get() + dx + dy;
            let steps = v.trunc() as i32;
            acc.set(v - steps as f64);
            if steps != 0 {
                set_cur(&b, wid);
                for _ in 0..steps.abs() {
                    cycle(&b, steps.signum());
                }
            }
            glib::Propagation::Stop
        });
        ui.strip_scroll.add_controller(sc);
    }
    // a tab dropped on this window's title bar (not on a tab) moves to the end of this window
    if let Some(bar) = ui.win.titlebar() {
        let dt = gtk::DropTarget::new(u32::static_type(), gdk::DragAction::MOVE);
        let b = c();
        dt.connect_drop(move |_, v, _, _| {
            let Ok(from) = v.get::<u32>() else { return false };
            b.borrow_mut().drag.taken = true;
            let b = b.clone();
            glib::idle_add_local_once(move || move_to_window(&b, from, Some(wid), None));
            true
        });
        bar.add_controller(dt);
    }
    // anywhere else in the window (toolbar...): a tab from another window moves here, our own stays put
    if let Some(col) = ui.win.child() {
        let dt = gtk::DropTarget::new(u32::static_type(), gdk::DragAction::MOVE);
        let b = c();
        dt.connect_drop(move |_, v, _, _| {
            let Ok(from) = v.get::<u32>() else { return false };
            b.borrow_mut().drag.taken = true;
            let b = b.clone();
            glib::idle_add_local_once(move || move_to_window(&b, from, Some(wid), None));
            true
        });
        col.add_controller(dt);
    }
    split::wire_drop_zone(b, wid, &ui);
    {
        let m = gtk::EventControllerMotion::new();
        let b = c();
        let over = ui.over.clone();
        let win = ui.win.clone();
        m.connect_motion(move |_, x, y| {
            if let Some(top) = win.child() {
                if let Some(p) = over.compute_point(&top, &gtk::graphene::Point::new(x as f32, y as f32)) {
                    b.borrow_mut().x.last_ptr = Some((wid, p.x() as f64, p.y() as f64));
                }
            }
        });
        ui.over.add_controller(m);
    }
    gestures::wire(b, wid, &ui);
    { let b = c(); ui.tl_btn.connect_clicked(move |btn| tablist::open(&b, btn)); }
    siteinfo::attach(b, wid, &ui.sec);
    { let b = c(); ui.eng.connect_clicked(move |btn| { set_cur(&b, wid); engine_menu(&b, btn); }); }
    { let b = c(); ui.st_cog.connect_clicked(move |_| { set_cur(&b, wid); open_page(&b, "my://settings"); }); }
    { let b = c(); ui.st_lock.connect_clicked(move |_| lock::lock_now(&b)); }
    for (btn, page) in [(&ui.st_hist, "my://history"), (&ui.st_bm, "my://bookmarks"), (&ui.st_notes, "my://notes")] {
        let b = c();
        btn.connect_clicked(move |_| {
            set_cur(&b, wid);
            open_page(&b, page);
        });
    }
    {
        let b = c();
        ui.st_dash.connect_clicked(move |_| {
            set_cur(&b, wid);
            let u = dashboard_url(&b);
            if !u.is_empty() {
                new_tab(&b, Some(&u), false, false);
            }
        });
    }
    { let b = c(); ui.st_home.connect_clicked(move |_| { set_cur(&b, wid); homenet::toggle(&b); }); }
    { let b = c(); ui.st_dl.connect_clicked(move |_| { set_cur(&b, wid); open_page(&b, "my://downloads"); }); }
    { let b = c(); ui.st_pct.connect_clicked(move |_| { set_cur(&b, wid); zoom(&b, 0); }); }
    {
        let b = c();
        ui.st_zoom.connect_value_changed(move |sc| {
            if b.borrow().x.st_guard {
                return;
            }
            set_cur(&b, wid);
            zoom_to(&b, sc.value() / 100.0);
        });
    }
    // Ctrl + mouse wheel over the page zooms
    {
        let sc = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        sc.set_propagation_phase(gtk::PropagationPhase::Capture);
        let b = c();
        let acc = std::cell::Cell::new(0.0f64);
        sc.connect_scroll(move |ctl, _, dy| {
            if !ctl.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                return glib::Propagation::Proceed;
            }
            let v = acc.get() + dy;
            let steps = v.trunc() as i32;
            acc.set(v - steps as f64);
            if steps != 0 {
                set_cur(&b, wid);
                // wheel up = bigger
                zoom(&b, -steps.signum());
            }
            glib::Propagation::Stop
        });
        ui.over.add_controller(sc);
    }

    {
        // next to a private tab, + opens another private tab
        let b = c();
        ui.plus.connect_clicked(move |_| {
            set_cur(&b, wid);
            let private = { let br = b.borrow(); br.tabs.iter().find(|t| t.id == br.active).is_some_and(|t| t.private) };
            new_tab(&b, None, private, false);
        });
    }
    {
        // right-click on +: a normal or a private tab
        let b = c();
        let rc = gtk::GestureClick::new();
        rc.set_button(3);
        let plus = ui.plus.clone();
        rc.connect_pressed(move |g, _, _, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
            set_cur(&b, wid);
            let (b1, b2) = (b.clone(), b.clone());
            popup_menu(&plus, None, vec![
                item("New tab\tCtrl+T", move || { new_tab(&b1, None, false, false); }),
                item("New private tab", move || { new_tab(&b2, None, true, false); }),
            ]);
        });
        ui.plus.add_controller(rc);
    }
    { let b = c(); ui.back.connect_clicked(move |_| go_back(&b)); }
    { let b = c(); ui.fwd.connect_clicked(move |_| { if let Some(v) = active_view(&b) { v.go_forward(); } }); }
    {
        let b = c();
        ui.reload.connect_clicked(move |_| {
            if let Some(v) = active_view(&b) {
                if v.is_loading() { v.stop_loading(); } else { v.reload(); }
            }
        });
    }
    { let b = c(); ui.home.connect_clicked(move |_| { let h = s_str(&b.borrow().settings, "general.homepage"); go(&b, &h); }); }
    {
        let b = c();
        ui.shield.connect_clicked(move |_| {
            set_cur(&b, wid);
            extra::toggle_site_blocking(&b);
        });
    }
    { let b = c(); ui.star.connect_clicked(move |_| open_bookmark_popup(&b)); }
    { let b = c(); ui.dl.connect_clicked(move |w| dlpanel::open(&b, w)); }
    { let b = c(); ui.profile.connect_clicked(move |btn| { set_cur(&b, wid); profile_menu(&b, btn); }); }
    { let b = c(); ui.reader.connect_clicked(move |_| extra::toggle_reader(&b)); }
    if let Some(k) = named_button(ui.urlbox.upcast_ref(), "url-key") {
        let b = c();
        k.set_visible(false);
        k.connect_clicked(move |_| { set_cur(&b, wid); pwui::key_clicked(&b); });
    }
    { let b = c(); ui.menu.connect_clicked(move |_| main_menu(&b)); }

    // update bar
    {
        let b = c();
        ui.upd_go.connect_clicked(move |_| update::go(&b));
    }
    {
        let b = c();
        ui.upd_later.connect_clicked(move |_| update::hide(&b));
    }

    // address bar
    {
        let b = c();
        ui.url.connect_changed(move |_| {
            let (guard, focus) = {
                let br = b.borrow();
                (br.url_guard, br.url_focus)
            };
            if guard || !focus {
                return;
            }
            b.borrow_mut().url_dirty = true;
            update_suggestions(&b);
        });
    }
    {
        // right-click in the address bar: Paste and Go after GTK's own cut / copy / paste
        let b = c();
        let menu = gio::Menu::new();
        menu.append(Some("Paste and Go"), Some("mb.pastego"));
        ui.url.set_extra_menu(Some(&menu));
        let grp = gio::SimpleActionGroup::new();
        let a = gio::SimpleAction::new("pastego", None);
        a.connect_activate(move |_, _| {
            let Some(d) = gdk::Display::default() else { return };
            let b = b.clone();
            d.clipboard().read_text_async(None::<&gio::Cancellable>, move |r| {
                if let Ok(Some(t)) = r {
                    let t = t.trim().to_string();
                    if !t.is_empty() {
                        go(&b, &t);
                    }
                }
            });
        });
        grp.add_action(&a);
        ui.url.insert_action_group("mb", Some(&grp));
    }
    {
        let b = c();
        ui.url.connect_activate(move |e| {
            let it = {
                let br = b.borrow();
                if br.sel >= 0 { br.suggest.get(br.sel as usize).cloned() } else { None }
            };
            match it {
                Some(it) => run_item(&b, &it),
                None => {
                    let t = e.text().to_string();
                    let ui = b.borrow().ui.clone();
                    ui.sug_pop.popdown();
                    go(&b, &t);
                }
            }
        });
    }
    {
        let b = c();
        ui.sug_list.connect_row_activated(move |_, row| {
            let it = b.borrow().suggest.get(row.index() as usize).cloned();
            if let Some(it) = it {
                run_item(&b, &it);
            }
        });
    }
    {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let b = c();
        keys.connect_key_pressed(move |_, key, _, st| {
            let stop = glib::Propagation::Stop;
            match key {
                gdk::Key::Down => {
                    if suggest_nav(&b, 1) { return stop; }
                }
                gdk::Key::Up => {
                    if suggest_nav(&b, -1) { return stop; }
                }
                gdk::Key::Escape => {
                    let ui = b.borrow().ui.clone();
                    if ui.sug_pop.is_visible() {
                        ui.sug_pop.popdown();
                        let typed = b.borrow().typed.clone();
                        let ui = b.borrow().ui.clone();
                        set_url_text(&b, &ui, &typed);
                    } else {
                        b.borrow_mut().url_dirty = false;
                        if let Some(v) = active_view(&b) {
                            v.grab_focus();
                        }
                        push(&b);
                    }
                    return stop;
                }
                gdk::Key::Delete if st.contains(gdk::ModifierType::SHIFT_MASK) => {
                    let u = {
                        let br = b.borrow();
                        if br.sel >= 0 { br.suggest.get(br.sel as usize).filter(|x| x["forgettable"].as_bool().unwrap_or(false)).and_then(|x| x["url"].as_str().map(|s| s.to_string())) } else { None }
                    };
                    if let Some(u) = u {
                        data::forget_url(&b, &u);
                        schedule_save(&b);
                        let typed = b.borrow().typed.clone();
                        let ui = b.borrow().ui.clone();
                        set_url_text(&b, &ui, &typed);
                        update_suggestions(&b);
                        return stop;
                    }
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
        ui.url.add_controller(keys);
    }
    {
        let focus = gtk::EventControllerFocus::new();
        let b1 = c();
        let eng1 = ui.eng.clone();
        focus.connect_enter(move |_| {
            eng1.set_visible(true);
            b1.borrow_mut().url_focus = true;
            push(&b1);
            let u = b1.borrow().ui.url.clone();
            glib::idle_add_local_once(move || u.select_region(0, -1));
        });
        let b2 = c();
        let eng2 = ui.eng.clone();
        focus.connect_leave(move |_| {
            b2.borrow_mut().url_focus = false;
            let b = b2.clone();
            let eng = eng2.clone();
            glib::timeout_add_local_once(Duration::from_millis(180), move || {
                if b.borrow().url_focus {
                    return;
                }
                // the engine button hides again, unless its menu is what took the focus
                let menu_open = std::iter::successors(eng.first_child(), |w| w.next_sibling()).any(|w| w.is::<gtk::Popover>() && w.is_visible());
                if !menu_open {
                    eng.set_visible(false);
                }
                let ui = b.borrow().ui.clone();
                ui.sug_pop.popdown();
                b.borrow_mut().url_dirty = false;
                push(&b);
            });
        });
        ui.url.add_controller(focus);
    }

    // find bar
    { let b = c(); ui.find_entry.connect_search_changed(move |e| do_find(&b, &e.text())); }
    { let b = c(); ui.find_entry.connect_activate(move |_| find_step(&b, true)); }
    { let b = c(); ui.find_entry.connect_next_match(move |_| find_step(&b, true)); }
    { let b = c(); ui.find_entry.connect_previous_match(move |_| find_step(&b, false)); }
    { let b = c(); ui.find_entry.connect_stop_search(move |_| close_find(&b, true)); }
    {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let b = c();
        keys.connect_key_pressed(move |_, key, _, st| {
            if (key == gdk::Key::Return || key == gdk::Key::KP_Enter) && st.contains(gdk::ModifierType::SHIFT_MASK) {
                find_step(&b, false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        ui.find_entry.add_controller(keys);
    }
    let find_root: gtk::Widget = ui.find_rev.clone().upcast();
    if let Some(btn) = named_button(&find_root, "find-prev") { let b = c(); btn.connect_clicked(move |_| find_step(&b, false)); }
    if let Some(btn) = named_button(&find_root, "find-next") { let b = c(); btn.connect_clicked(move |_| find_step(&b, true)); }
    if let Some(btn) = named_button(&find_root, "find-close") { let b = c(); btn.connect_clicked(move |_| close_find(&b, true)); }

    // bookmark popup
    let bm_root: gtk::Widget = ui.bm_pop.child().unwrap_or_else(|| ui.bm_pop.clone().upcast());
    if let Some(btn) = named_button(&bm_root, "bm-done") { let b = c(); btn.connect_clicked(move |_| bookmark_popup_done(&b)); }
    if let Some(btn) = named_button(&bm_root, "bm-remove") {
        let b = c();
        btn.connect_clicked(move |_| {
            let ui = b.borrow().ui.clone();
            let url = b.borrow().tabs.iter().find(|t| t.id == b.borrow().active).map(|t| t.url.clone()).unwrap_or_default();
            bookmark_remove(&b, &url);
            data::touch(&b);
            ui.bm_pop.popdown();
        });
    }
    { let b = c(); ui.bm_title.connect_activate(move |_| bookmark_popup_done(&b)); }
    { let b = c(); ui.bm_new.connect_activate(move |_| bookmark_popup_done(&b)); }

    // the tab width follows the window width
    { let b = c(); ui.win.connect_default_width_notify(move |_| push(&b)); }
    {
        let b = c();
        let ui = ui.clone();
        ui.clone().win.connect_maximized_notify(move |w| {
            icons::set(&ui.maxi, if w.is_maximized() { "win-restore" } else { "win-max" });
            ui.maxi.set_tooltip_text(Some(if w.is_maximized() { "Restore" } else { "Maximise" }));
            push(&b);
        });
    }
    {
        let b = c();
        let ui = ui.clone();
        ui.clone().win.connect_fullscreened_notify(move |w| {
            if !w.is_fullscreen() {
                ui.toolbar.set_visible(true);
            }
            push(&b);
        });
    }

    // keyboard shortcuts for the whole window
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let b = c();
        keys.connect_key_pressed(move |_, key, _, st| {
            set_cur(&b, wid);
            shortcut(&b, key, st)
        });
    }
    ui.win.add_controller(keys);
    {
        let b = c();
        ui.win.connect_close_request(move |_| {
            window_closed(&b, wid);
            glib::Propagation::Proceed
        });
    }
}

fn focus_url(b: &B) {
    let ui = b.borrow().ui.clone();
    ui.url.grab_focus();
    ui.url.select_region(0, -1);
}

fn shortcut(b: &B, key: gdk::Key, st: gdk::ModifierType) -> glib::Propagation {
    let stop = glib::Propagation::Stop;
    let ctrl = st.contains(gdk::ModifierType::CONTROL_MASK);
    let shift = st.contains(gdk::ModifierType::SHIFT_MASK);
    let alt = st.contains(gdk::ModifierType::ALT_MASK);
    if lock::is_locked() {
        // only the cover's password field takes keys
        return glib::Propagation::Proceed;
    }
    let ui = b.borrow().ui.clone();
    if key == gdk::Key::Escape && ui.find_rev.reveals_child() {
        close_find(b, true);
        return stop;
    }
    if alt && !ctrl && key == gdk::Key::Left {
        go_back(b);
        return stop;
    }
    if alt && !ctrl && key == gdk::Key::Right {
        if let Some(v) = active_view(b) { v.go_forward(); }
        return stop;
    }
    if alt && !ctrl && key == gdk::Key::Home {
        let h = s_str(&b.borrow().settings, "general.homepage");
        go(b, &h);
        return stop;
    }
    match key {
        gdk::Key::F5 => { if let Some(v) = active_view(b) { v.reload(); } return stop; }
        gdk::Key::F6 => { focus_url(b); return stop; }
        gdk::Key::F11 => { toggle_fullscreen(b); return stop; }
        gdk::Key::F12 => { dev_tools(b); return stop; }
        _ => {}
    }
    if !ctrl {
        return glib::Propagation::Proceed;
    }
    if key == gdk::Key::Tab || key == gdk::Key::ISO_Left_Tab {
        cycle(b, if shift || key == gdk::Key::ISO_Left_Tab { -1 } else { 1 });
        return stop;
    }
    if key == gdk::Key::Page_Down { cycle(b, 1); return stop; }
    if key == gdk::Key::Page_Up { cycle(b, -1); return stop; }
    let ch = key.to_lower().to_unicode();
    match (ch, shift, alt) {
        (Some('t'), false, _) => { new_tab(b, None, false, false); }
        (Some('t'), true, _) => reopen_closed(b),
        (Some('a'), true, _) => { let btn = ui.tl_btn.clone(); tablist::open(b, &btn); }
        (Some('s'), _, true) => split::toggle(b),
        (Some('n'), false, _) => open_window(b, false),
        (Some('n'), true, _) => open_window(b, true),
        (Some('s'), true, _) => screenshot(b),
        (Some('u'), false, _) => view_source(b),
        (Some('w'), _, _) => { let id = b.borrow().active; close_tab(b, id); }
        (Some('l'), true, false) => lock::lock_now(b),
        (Some('l'), _, _) | (Some('k'), _, _) => focus_url(b),
        (Some('r'), false, true) => extra::toggle_reader(b),
        (Some('r'), _, false) => { if let Some(v) = active_view(b) { if shift { v.reload_bypass_cache(); } else { v.reload(); } } }
        (Some('f'), _, _) => open_find(b),
        (Some('g'), _, _) => { if ui.find_rev.reveals_child() { find_step(b, !shift); } else { open_find(b); } }
        (Some('d'), _, _) => open_bookmark_popup(b),
        (Some('h'), _, _) => open_page(b, "my://history"),
        (Some('j'), _, _) => open_page(b, "my://downloads"),
        (Some('o'), true, _) => open_page(b, "my://bookmarks"),
        (Some('p'), false, _) => print(b),
        (Some('p'), true, false) => { new_tab(b, None, true, false); }
        (Some('q'), _, _) => { save_all(&b.borrow()); quit(); }
        (Some('+'), _, _) | (Some('='), _, _) => zoom(b, 1),
        (Some('-'), _, _) => zoom(b, -1),
        (Some('0'), _, _) => zoom(b, 0),
        (Some(c), false, false) if ('1'..='9').contains(&c) => {
            let id = {
                let br = b.borrow();
                let mine: Vec<u32> = br.tabs.iter().filter(|t| t.win == br.cur).map(|t| t.id).collect();
                let i = c as usize - '1' as usize;
                if c == '9' { mine.last().copied() } else { mine.get(i).copied() }
            };
            if let Some(id) = id { switch_tab(b, id); }
        }
        _ => return glib::Propagation::Proceed,
    }
    stop
}

// ---------------------------------------------------------------- start up

/// Settings > General > Video decoding of the profile being started, read before GTK starts because GStreamer
/// takes its decoder ranks from the environment ("auto" when unset).
fn video_decode_mode() -> String {
    let f = extra::profile_dir(&extra::profile_id()).join("settings.json");
    std::fs::read_to_string(f)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.pointer("/general/videoDecode").and_then(|x| x.as_str()).map(|x| x.to_string()))
        .unwrap_or_else(|| "auto".into())
}

fn main() {
    // NVIDIA: GStreamer picks the VA decoders that nvidia-vaapi-driver provides, and WebKit shows their frames
    // as solid green, so those stay off. Video is decoded on the graphics card through NVIDIA's own decoders
    // (nvcodec: nvh264dec, nvvp9dec, nvav1dec...) instead; decoding everything on the processor made 1080p video
    // unbearably slow. Settings > General > Video decoding = "software" goes back to processor-only decoding.
    // The user can still set GST_PLUGIN_FEATURE_RANK themselves.
    if std::env::var_os("GST_PLUGIN_FEATURE_RANK").is_none() && std::path::Path::new("/proc/driver/nvidia/version").exists() {
        let va = "vah264dec:0,vah265dec:0,vavp8dec:0,vavp9dec:0,vaav1dec:0,vampeg2dec:0,vaapih264dec:0,vaapih265dec:0,vaapivp9dec:0,vaapiav1dec:0";
        let nv = ["nvh264dec", "nvh265dec", "nvvp8dec", "nvvp9dec", "nvav1dec", "nvh264sldec", "nvh265sldec", "nvvp8sldec", "nvvp9sldec", "nvav1sldec"];
        let ranks = if video_decode_mode() == "software" {
            format!("{va},{}", nv.iter().map(|d| format!("{d}:0")).collect::<Vec<_>>().join(","))
        } else {
            // above avdec_* (PRIMARY = 256) so the card wins whenever it can play the format
            format!("{va},{}", nv.iter().map(|d| format!("{d}:300")).collect::<Vec<_>>().join(","))
        };
        std::env::set_var("GST_PLUGIN_FEATURE_RANK", ranks);
    }
    // Software-decoded frames still went green there: WebKit's DMABuf video sink hands them to the NVIDIA driver as
    // GBM buffers (WebKit bug 260654). The GL sink uploads them as plain textures instead.
    if std::env::var_os("WEBKIT_GST_DMABUF_SINK_DISABLED").is_none() && std::path::Path::new("/proc/driver/nvidia/version").exists() {
        std::env::set_var("WEBKIT_GST_DMABUF_SINK_DISABLED", "1");
    }
    // Turning off the DMABuf renderer (WEBKIT_DISABLE_DMABUF_RENDERER=1) fixed the green video but made pages draw
    // slowly (Hotmail, slideshows). Keep the fast renderer and hand video frames over without GL instead.
    if std::env::var_os("WEBKIT_GST_DISABLE_GL_SINK").is_none() && std::path::Path::new("/proc/driver/nvidia/version").exists() {
        std::env::set_var("WEBKIT_GST_DISABLE_GL_SINK", "1");
    }
    glib::set_prgname(Some("mbrowser-gtk4"));
    glib::set_application_name("mbrowser");
    gtk::init().expect("could not start GTK (is a display available?)");
    // a profile password (or "ask which profile at start") is asked for before anything opens
    if !lock::gate() {
        return;
    }
    let root = find_root();
    let profile = extra::profile_id();
    let data = extra::profile_dir(&profile);
    let _ = std::fs::create_dir_all(&data);
    log::init(&data);
    log::log(&format!("start: build {}, profile {profile}, GTK {}.{}.{}, WebKitGTK {}.{}.{}", update::build(), gtk::major_version(), gtk::minor_version(), gtk::micro_version(), webkit6::functions::major_version(), webkit6::functions::minor_version(), webkit6::functions::micro_version()));
    let cache = PathBuf::from(std::env::var("XDG_CACHE_HOME").unwrap_or_else(|_| format!("{}/.cache", std::env::var("HOME").unwrap_or_else(|_| ".".into()))))
        .join("mbrowser-gtk4")
        .join(&profile);
    let hook: Hook = Rc::new(RefCell::new(None));

    let ctx = WebContext::default().expect("web context");
    register_scheme(&ctx, &hook);
    let web_dir = data.join("web").to_string_lossy().to_string();
    let cache_dir = cache.to_string_lossy().to_string();
    let ns = NetworkSession::new(Some(web_dir.as_str()), Some(cache_dir.as_str()));
    let pns = NetworkSession::new_ephemeral();
    // keep cookies (and so sign-ins) across restarts and updates: WebKit keeps them in memory only unless told where to store them
    let _ = std::fs::create_dir_all(data.join("web"));
    if let Some(cm) = ns.cookie_manager() {
        cm.set_persistent_storage(&data.join("web").join("cookies.sqlite").to_string_lossy(), webkit6::CookiePersistentStorage::Sqlite);
    }
    // test switch: accept third-party cookies like Chrome/Electron (WebKit's default refuses them)
    if std::env::var_os("MB_3PCOOKIES").is_some() {
        for s in [&ns, &pns] {
            if let Some(cm) = s.cookie_manager() {
                cm.set_accept_policy(webkit6::CookieAcceptPolicy::Always);
            }
        }
    }
    for s in [&ns, &pns] {
        if let Some(m) = s.website_data_manager() {
            m.set_favicons_enabled(true);
        }
    }

    // settings: the defaults from the Electron version, with what was saved on top
    let mut settings: Value = serde_json::from_str(include_str!("../data/defaults.json")).unwrap_or(json!({}));
    if let Some(saved) = read_json(&data.join("settings.json")) {
        merge(&mut settings, &saved);
    }
    if std::env::var_os("MB_NETLOG").is_some() {
        println!(
            "MBNET start build={} homeNetwork={} blockTrackers={} thirdPartyCookies={} itp={}",
            option_env!("MB_BUILD").unwrap_or("dev"),
            s_bool(&settings, "general.homeNetwork", false),
            s_bool(&settings, "privacy.blockTrackers", true),
            std::env::var_os("MB_3PCOOKIES").is_some(),
            ns.is_itp_enabled()
        );
    }
    let themes: Vec<Value> = serde_json::from_str(include_str!("../data/themes.json")).unwrap_or_default();
    let bookmarks: Vec<Value> = read_json(&data.join("bookmarks.json")).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let history: Vec<Value> = read_json(&data.join("history.json")).and_then(|v| v.as_array().cloned()).unwrap_or_default();

    let css = gtk::CssProvider::new();
    if let Some(d) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&d, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    let zooms: std::collections::HashMap<String, f64> = read_json(&data.join("zoom.json"))
        .and_then(|v| v.as_object().map(|m| m.iter().filter_map(|(k, v)| v.as_f64().map(|z| (k.clone(), z))).collect()))
        .unwrap_or_default();
    let ui = Rc::new(build_ui(&root));
    let br = Br {
        ui: ui.clone(),
        wins: vec![Win { id: 1, ui: ui.clone(), active: 0, strip_order: vec![], tool_key: String::new(), private: false, split: vec![], split_root: None, split_cols: vec![] }],
        cur: 1,
        next_win: 2,
        css,
        zooms,
        ctx, ns: ns.clone(), pns: pns.clone(), tabs: vec![], active: 0, next: 1, settings, bookmarks, history, downloads: vec![], themes,
        closed: read_json(&data.join("closed.json")).and_then(|v| v.as_array().cloned()).unwrap_or_default().into_iter().filter(|c| c["url"].is_string()).collect(),
        root, data: data.clone(), drag: DragSt::default(), gest: None, suggest: vec![], sel: -1, typed: String::new(), url_focus: false, url_dirty: false, url_guard: false, push_pending: false,
        save_pending: false, dl_next: 0, hook: hook.clone(), css_key: String::new(),
        prof_name: extra::profile_info(&profile)["name"].as_str().unwrap_or("Default").to_string(), prof_av: { let p = extra::profile_info(&profile); (p["color"].as_str().unwrap_or("").to_string(), p["avatar"].as_str().unwrap_or("").to_string()) }, upd: update::Upd::default(), x: Ext::default(),
    };
    let b: B = Rc::new(RefCell::new(br));
    *hook.borrow_mut() = Some(b.clone());
    {
        let mut br = b.borrow_mut();
        br.x.defaults = serde_json::from_str(include_str!("../data/defaults.json")).unwrap_or(json!({}));
        let data = br.data.clone();
        br.x.tl_fold = read_json(&data.join("tablist.json")).and_then(|v| v["fold"].as_array().cloned()).unwrap_or_default().iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect();
        data::load_files(&mut br);
    }
    wire_ui(&b, 1);
    apply_theme(&b);
    build_toolbar(&b, 1);
    vault::init(&b);
    // put the chosen program icon where the desktop looks for it (once, or when the AppImage moved)
    {
        let (root, kind) = { let br = b.borrow(); (br.root.clone(), s_str(&br.settings, "appearance.icon")) };
        let home = std::env::var("HOME").unwrap_or_default();
        let have = PathBuf::from(&home).join(".local/share/icons/hicolor/128x128/apps/mbrowser-gtk4.png").exists();
        let entry = std::fs::read_to_string(PathBuf::from(&home).join(".local/share/applications/mbrowser-gtk4.desktop")).unwrap_or_default();
        let moved = std::env::var("APPIMAGE").is_ok_and(|a| !entry.contains(&a));
        if !have || moved {
            extra::install_icon(&root, if kind.is_empty() { "white-m" } else { &kind });
        }
    }
    sync::init(&b);
    mitm::init(&b);
    homenet::init(&b);
    homenet::init_local(&b);
    update::init(&b);
    extra::init_blocker(&b);
    hook_downloads(&ns, &b);
    hook_downloads(&pns, &b);
    ui.win.present();

    // tabs: from the command line, else the last session, else a new tab
    let cli: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect();
    if !cli.is_empty() {
        for u in &cli {
            let url = normalize(&b.borrow().settings, u);
            new_tab(&b, Some(&url), false, false);
        }
    } else {
        // --restore: restarted after an update, so bring the tabs back whatever the startup setting says
        let restore = std::env::args().any(|a| a == "--restore") || s_str(&b.borrow().settings, "general.startup") == "restore";
        let session = read_json(&data.join("session.json")).unwrap_or(json!({}));
        // every saved window; older sessions only have "tabs"
        let windows: Vec<Vec<Value>> = match session["windows"].as_array() {
            Some(w) => w.iter().filter_map(|w| w["tabs"].as_array().cloned()).filter(|t| !t.is_empty()).collect(),
            None => session["tabs"].as_array().cloned().filter(|t| !t.is_empty()).into_iter().collect(),
        };
        if restore && !windows.is_empty() {
            let lazy = s_bool(&b.borrow().settings, "tabs.lazyBackground", true);
            for (i, tabs) in windows.iter().enumerate() {
                let wid = if i == 0 { 1 } else { new_window(&b, false) };
                let mut first = None;
                let mut act = None;
                let mut split_ids = vec![];
                for t in tabs {
                    let Some(u) = t["url"].as_str() else { continue };
                    let active = t["active"].as_bool().unwrap_or(false);
                    let title = t["t"].as_str().map(|s| s.to_string());
                    let v = open_tab(&b, NewTab { url: Some(u), background: true, win: Some(wid), lazy: lazy && !active, title, at_end: true, ..Default::default() });
                    let id = b.borrow().tabs.iter().find(|x| x.view == v).map(|x| x.id).unwrap_or(0);
                    first.get_or_insert(id);
                    with_tab(&b, id, |x| {
                        x.pinned = t["pinned"].as_bool().unwrap_or(false);
                        x.custom = t["title"].as_str().map(|s| s.to_string());
                        x.group = t["group"].as_str().map(|s| s.to_string());
                    });
                    if t["split"].as_bool().unwrap_or(false) {
                        split_ids.push(id);
                    }
                    if active {
                        act = Some(id);
                    }
                }
                extra::prune_stacks(&mut b.borrow_mut());
                if split_ids.len() >= 2 {
                    if let Some(w) = b.borrow_mut().wins.iter_mut().find(|w| w.id == wid) {
                        w.split = split_ids;
                    }
                    split::rebuild(&b, wid);
                }
                if let Some(f) = act.or(first) {
                    switch_tab(&b, f);
                }
            }
            set_cur(&b, 1);
            ui.win.present();
        } else {
            new_tab(&b, None, false, false);
        }
    }
    // after Reset all data: start with the setup wizard
    if std::env::args().any(|a| a == "--welcome") {
        wizard::open(&b);
    }

    let main_loop = glib::MainLoop::new(None, false);
    MAIN.with(|m| *m.borrow_mut() = Some(main_loop.clone()));
    main_loop.run();
}
