//! Home network mode, as lib/homenet.js + lib/hometunnel.js in the Electron version.
//!
//! Addresses on the home network (192.168.x.x, router.lan, nas:8080 ...) go through the sync server's tunnel
//! (`GET /api/tunnel`, `Upgrade: mbtunnel`), so they reach the HOME network instead of the one this computer is on.
//! WebView2 takes its proxy settings once, when the browser starts, so a small proxy on 127.0.0.1 is always
//! running: a PAC script sends home-looking addresses to it (with DIRECT as the fallback), and the proxy decides
//! each time: through the tunnel while home network mode is on, straight out otherwise (CONNECT is a byte pipe).
//! The Linux test build sends everything to the proxy instead (WebKitGTK has no PAC).
//! Servers, sign-ins and the switch are per profile (`homenet.json`, same shape as Electron's; tokens stored "p:").

use super::*;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// What the proxy threads need to open a tunnel.
#[derive(Clone, Default)]
pub struct Cfg {
    server: String,
    token: String,
    device: String,
    ranges: String,
}

#[derive(Default)]
pub struct Home {
    /// requests are going through the proxy now
    pub active: bool,
    /// a server with a sign-in (or the sync key) is set up, so the chip can turn it on
    pub ready: bool,
    /// bumped by every apply, so an older server check that comes back late is ignored
    gen: u32,
}

// ---------------------------------------------------------------- the store (homenet.json)

fn file(b: &B) -> PathBuf {
    b.borrow().data.join("homenet.json")
}

fn load(b: &B) -> Value {
    let j = read_json(&file(b)).unwrap_or(json!({}));
    json!({
        "servers": j["servers"].as_array().cloned().unwrap_or_default(),
        "active": j["active"].as_str().unwrap_or(""),
        "ranges": j["ranges"].as_str().unwrap_or(""),
    })
}

fn save(b: &B, d: &Value) {
    write_private(&file(b), &d.to_string());
    recompute(b);
}

/// Electron keeps tokens encrypted with the OS keychain ("e:"); this build stores them plain ("p:", file is 0600).
fn tok(s: &Value) -> String {
    s["token"].as_str().and_then(|t| t.strip_prefix("p:")).unwrap_or("").to_string()
}

fn clean(u: &str) -> String {
    u.trim().trim_end_matches('/').to_string()
}

fn sync_url(b: &B) -> String {
    let br = b.borrow();
    if s_str(&br.settings, "sync.server").is_empty() || s_str(&br.settings, "sync.token").is_empty() {
        return String::new();
    }
    clean(&s_str(&br.settings, "sync.server"))
}

fn view(b: &B) -> Value {
    let mut d = load(b);
    let su = sync_url(b);
    if d["servers"].as_array().map_or(true, |a| a.is_empty()) && !su.is_empty() {
        let _ = add(b, "My sync server", &su);
        d = load(b);
    }
    let servers: Vec<Value> = d["servers"].as_array().cloned().unwrap_or_default().iter().map(|s| json!({
        "id": s["id"], "name": s["name"], "url": s["url"], "key": s["key"].as_bool().unwrap_or(false),
        "user": s["user"].as_str().unwrap_or(""), "signedIn": !tok(s).is_empty(),
    })).collect();
    json!({"active": d["active"], "ranges": d["ranges"], "servers": servers, "syncUrl": su})
}

fn add(b: &B, name: &str, url: &str) -> Result<(), String> {
    let u = clean(url);
    let host = u.strip_prefix("https://").or_else(|| u.strip_prefix("http://")).unwrap_or("").split('/').next().unwrap_or("").to_string();
    if host.is_empty() {
        return Err("That is not a valid server address (it should start with https:// or http://).".into());
    }
    let mut d = load(b);
    if d["servers"].as_array().is_some_and(|a| a.iter().any(|s| s["url"].as_str() == Some(u.as_str()))) {
        return Err("That server is already in the list.".into());
    }
    let id: String = vault::rand_bytes(6).iter().map(|x| format!("{x:02x}")).collect();
    let name = name.trim().chars().take(40).collect::<String>();
    let name = if name.is_empty() { host } else { name };
    if let Some(a) = d["servers"].as_array_mut() {
        a.push(json!({"id": id, "name": name, "url": u, "key": false, "user": "", "token": ""}));
    }
    if d["active"].as_str().unwrap_or("").is_empty() {
        d["active"] = json!(id);
    }
    save(b, &d);
    Ok(())
}

fn with_server(b: &B, id: &str, f: impl FnOnce(&mut Value)) {
    let mut d = load(b);
    if let Some(s) = d["servers"].as_array_mut().and_then(|a| a.iter_mut().find(|s| s["id"].as_str() == Some(id))) {
        f(s);
        save(b, &d);
    }
}

fn get(b: &B, id: &str) -> Option<(String, String)> {
    let d = load(b);
    d["servers"].as_array()?.iter().find(|s| s["id"].as_str() == Some(id)).map(|s| (s["url"].as_str().unwrap_or("").to_string(), tok(s)))
}

/// The server requests go through, with the token to use, or None when nothing is set up.
fn active_cfg(b: &B) -> Option<Cfg> {
    let d = load(b);
    let a = d["servers"].as_array()?;
    let s = a.iter().find(|s| s["id"] == d["active"]).or_else(|| a.first())?;
    let url = s["url"].as_str().unwrap_or("").to_string();
    let (device, sync_server, sync_token) = {
        let br = b.borrow();
        (sync::device_name(&br.settings), clean(&s_str(&br.settings, "sync.server")), s_str(&br.settings, "sync.token"))
    };
    let token = if s["key"].as_bool().unwrap_or(false) {
        if sync_server == url && !sync_token.is_empty() { sync_token } else { String::new() }
    } else {
        tok(s)
    };
    if token.is_empty() {
        return None;
    }
    Some(Cfg { server: url, token, device, ranges: d["ranges"].as_str().unwrap_or("").to_string() })
}

fn recompute(b: &B) {
    let ready = active_cfg(b).is_some();
    b.borrow_mut().x.home.ready = ready;
    // a running proxy follows the new server / sign-in / ranges at once
    let cfg = active_cfg(b);
    let active = b.borrow().x.home.active;
    if let (true, Some((_, sh))) = (active, PROXY.get()) {
        if let Some(c) = &cfg {
            RANGES.with(|r| *r.borrow_mut() = c.ranges.clone());
        }
        *sh.lock().unwrap() = cfg;
    }
}

// ---------------------------------------------------------------- server calls (on a worker thread)

fn call(url: &str, path: &str, token: Option<&str>, body: Option<&Value>) -> Result<(u16, Value), String> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
    let full = format!("{url}{path}");
    let mut req = if body.is_some() { agent.post(&full) } else if path.ends_with("/logout") { agent.post(&full) } else { agent.get(&full) };
    if let Some(t) = token {
        req = req.set("authorization", &format!("Bearer {t}"));
    }
    let res = match body {
        Some(v) => req.set("content-type", "application/json").send_string(&v.to_string()),
        None if path.ends_with("/logout") => req.send_string(""),
        None => req.call(),
    };
    let (code, text) = match res {
        Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(c, r)) => (c, r.into_string().unwrap_or_default()),
        Err(e) => return Err(format!("Could not reach the server: {e}")),
    };
    Ok((code, serde_json::from_str(&text).unwrap_or(json!({}))))
}

fn login(url: &str, user: &str, pass: &str, otp: &str, device: &str) -> Value {
    let mut body = json!({"username": user, "password": pass, "device": device});
    let code = otp.trim();
    if !code.is_empty() {
        if code.len() == 6 && code.chars().all(|c| c.is_ascii_digit()) { body["totp"] = json!(code); } else { body["recovery"] = json!(code); }
    }
    match call(url, "/api/tunnel/login", None, Some(&body)) {
        Ok((200, j)) if j["token"].is_string() => json!({"token": j["token"], "user": j["user"]["username"].as_str().unwrap_or(user)}),
        Ok((404, _)) => json!({"error": "This server is too old for home network sign-in. Update the server image."}),
        Ok((c, j)) => json!({"error": j["error"].as_str().map(|s| s.to_string()).unwrap_or(format!("The server answered HTTP {c}.")), "needTotp": j["needTotp"].as_bool().unwrap_or(false)}),
        Err(e) => json!({"error": e}),
    }
}

fn logout(url: &str, token: &str) {
    let _ = call(url, "/api/tunnel/logout", Some(token), None);
}

/// None when the server is ready for this sign-in, else a readable problem.
fn check(cfg: &Cfg, key: bool) -> Option<String> {
    match call(&cfg.server, "/api/tunnel/status", Some(&cfg.token), None) {
        Err(e) => Some(e),
        Ok((404, _)) => Some("This server is too old for this. Update it, then try again.".into()),
        Ok((401, _)) => Some(if key { "The server rejected the sync key, or a proxy in front of it answered 401." } else { "Your home network sign-in expired. Sign in again under Settings → Home network." }.into()),
        Ok((403, j)) => Some(j["error"].as_str().unwrap_or("The server refused the sign-in.").to_string()),
        Ok((200, j)) if j["enabled"].as_bool() == Some(true) => None,
        Ok((200, _)) => Some("The tunnel is switched off on this server. Add ALLOW_TUNNEL=true to its settings and restart it.".into()),
        Ok((c, _)) => Some(format!("The server answered HTTP {c}.")),
    }
}

// ---------------------------------------------------------------- switching it on and off

/// Follow `general.homeNetwork`. `startup`: no server check first, and no complaint when nothing is set up.
pub fn apply(b: &B, startup: bool) {
    let want = s_bool(&b.borrow().settings, "general.homeNetwork", false);
    let gen = {
        let mut br = b.borrow_mut();
        br.x.home.gen += 1;
        br.x.home.gen
    };
    if !want {
        stop(b);
        return;
    }
    let Some(cfg) = active_cfg(b) else {
        if !startup {
            fail(b, "Add a server and sign in under Settings → Home network first.");
        }
        push(b);
        return;
    };
    if startup {
        start(b, cfg);
        return;
    }
    let key = load(b)["servers"].as_array().and_then(|a| a.iter().find(|s| s["url"].as_str() == Some(cfg.server.as_str())).map(|s| s["key"].as_bool().unwrap_or(false))).unwrap_or(false);
    let c2 = cfg.clone();
    let b2 = b.clone();
    vault::fetch_then(b, move || Ok(json!(check(&c2, key))), move |r| {
        if b2.borrow().x.home.gen != gen {
            return;
        }
        match r.ok().and_then(|v| v.as_str().map(|s| s.to_string())) {
            Some(problem) => fail(&b2, &problem),
            None => start(&b2, cfg),
        }
    });
}

static PROXY: std::sync::OnceLock<(u16, Arc<Mutex<Option<Cfg>>>)> = std::sync::OnceLock::new();

/// Start the local proxy before the first web view is made (its port goes into the browser's start options).
/// `ranges` = the custom home ranges saved in homenet.json, so the PAC script also sends those to the proxy.
pub fn early_start(data: &std::path::Path) {
    if PROXY.get().is_some() {
        return;
    }
    if let Ok(p) = start_proxy() {
        let _ = PROXY.set(p);
    }
    let ranges = read_json(&data.join("homenet.json")).and_then(|v| v["ranges"].as_str().map(|s| s.to_string())).unwrap_or_default();
    RANGES.with(|r| *r.borrow_mut() = ranges);
}

thread_local! {
    static RANGES: RefCell<String> = const { RefCell::new(String::new()) };
}

pub fn proxy_port() -> Option<u16> {
    PROXY.get().map(|p| p.0)
}

/// The PAC script: home-looking addresses to our proxy (DIRECT if it is not there), the rest DIRECT.
/// SOCKS5, not PROXY: as an HTTP proxy ours rewrote every plain-http request onto its own upstream connection
/// (`Connection: close`), and Dockhand on a LAN address timed out and dropped its live updates that way (fixed the
/// same way on Linux, where it was confirmed). Through SOCKS the browser talks to the device as if directly.
pub fn pac_script() -> Option<String> {
    let port = proxy_port()?;
    let (nets, names) = RANGES.with(|r| parse_ranges(&r.borrow()));
    let mut all_nets: Vec<(u32, u32)> = DEFAULT_NETS.to_vec();
    all_nets.extend(nets);
    let ipn = |n: u32| format!("{}.{}.{}.{}", n >> 24, (n >> 16) & 255, (n >> 8) & 255, n & 255);
    let net_checks: Vec<String> = all_nets.iter().map(|(n, m)| format!("isInNet(h,'{}','{}')", ipn(*n), ipn(*m))).collect();
    let name_checks: Vec<String> = names.iter().map(|n| if n.starts_with('.') { format!("dnsDomainIs(h,'{n}')") } else { format!("h=='{n}'") }).collect();
    let mut tests = vec!["(isPlainHostName(h)&&h!='localhost')".to_string()];
    for s in [".local", ".lan", ".home", ".home.arpa", ".internal"] {
        tests.push(format!("dnsDomainIs(h,'{s}')"));
    }
    tests.extend(name_checks);
    let ip_test = format!("(/^\\d+\\.\\d+\\.\\d+\\.\\d+$/.test(h)&&({}))", net_checks.join("||"));
    tests.push(ip_test);
    Some(format!(
        "function FindProxyForURL(u,host){{var h=host.toLowerCase();if(h=='localhost'||/^127\\./.test(h))return 'DIRECT';if({})return 'SOCKS5 127.0.0.1:{port}; DIRECT';return 'DIRECT';}}",
        tests.join("||")
    ))
}

fn start(b: &B, cfg: Cfg) {
    let Some((_, sh)) = PROXY.get() else {
        fail(b, "The local tunnel proxy could not start. Restart mbrowser and try again.");
        return;
    };
    RANGES.with(|r| *r.borrow_mut() = cfg.ranges.clone());
    *sh.lock().unwrap() = Some(cfg);
    b.borrow_mut().x.home.active = true;
    push(b);
}

fn stop(b: &B) {
    if let Some((_, sh)) = PROXY.get() {
        *sh.lock().unwrap() = None;
    }
    b.borrow_mut().x.home.active = false;
    push(b);
}

fn fail(b: &B, detail: &str) {
    stop(b);
    if s_bool(&b.borrow().settings, "general.homeNetwork", false) {
        data::apply_setting(b, "general.homeNetwork", json!(false));
    }
    let detail = detail.to_string();
    let b2 = b.clone();
    glib::timeout_add_local_once(Duration::from_millis(10), move || {
        let _ = &b2;
        rfd::MessageDialog::new().set_title("Could not turn on home network mode").set_description(detail.as_str()).set_buttons(rfd::MessageButtons::Ok).show();
    });
}

/// The status-bar chip and `home:toggle`.
pub fn toggle(b: &B) {
    let (active, ready, on) = {
        let br = b.borrow();
        (br.x.home.active, br.x.home.ready, s_bool(&br.settings, "general.homeNetwork", false))
    };
    if !active && !ready {
        new_tab(b, Some("my://settings#homenet"), false, false);
        return;
    }
    data::apply_setting(b, "general.homeNetwork", json!(!on));
}

/// Show the chip at all: something is set up, or it is on.
pub fn chip(b: &B) -> (bool, bool) {
    let br = b.borrow();
    (br.x.home.active || br.x.home.ready || s_bool(&br.settings, "general.homeNetwork", false), br.x.home.active)
}

pub fn init(b: &B) {
    recompute(b);
    apply(b, true);
}

fn refresh(b: &B) {
    if s_bool(&b.borrow().settings, "general.homeNetwork", false) {
        apply(b, false);
    } else {
        push(b);
    }
}

// ---------------------------------------------------------------- the settings page

pub fn invoke(b: &B, ch: &str, a: &[Value]) -> Option<Value> {
    Some(match ch {
        "homenet:list" => view(b),
        "homenet:add" => {
            let r = add(b, &arg_str(a, 0), &arg_str(a, 1));
            push(b);
            let mut v = view(b);
            if let Err(e) = r {
                v["error"] = json!(e);
            }
            v
        }
        "homenet:setRanges" => {
            let mut d = load(b);
            d["ranges"] = json!(arg_str(a, 0).chars().take(2000).collect::<String>());
            save(b, &d);
            view(b)
        }
        "homenet:select" => {
            let id = arg_str(a, 0);
            let mut d = load(b);
            if d["servers"].as_array().is_some_and(|s| s.iter().any(|s| s["id"].as_str() == Some(id.as_str()))) {
                d["active"] = json!(id);
                save(b, &d);
            }
            refresh(b);
            view(b)
        }
        "homenet:setKey" => {
            let on = a.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            with_server(b, &arg_str(a, 0), |s| s["key"] = json!(on));
            refresh(b);
            view(b)
        }
        "home:toggle" => {
            toggle(b);
            json!(true)
        }
        _ => return None,
    })
}

pub fn async_invoke(b: &B, ch: &str, a: &[Value], src: &str, id: u64) -> bool {
    let src = src.to_string();
    match ch {
        "homenet:login" => {
            let sid = arg_str(a, 0);
            let f = a.get(1).cloned().unwrap_or(json!({}));
            let Some((url, _)) = get(b, &sid) else {
                let mut v = view(b);
                v["error"] = json!("Unknown server.");
                answer(b, &src, id, v);
                return true;
            };
            let device = sync::device_name(&b.borrow().settings);
            let g = |k: &str| f[k].as_str().unwrap_or("").to_string();
            let (u, p, o) = (g("username"), g("password"), g("otp"));
            let b2 = b.clone();
            vault::fetch_then(b, move || Ok(login(&url, &u, &p, &o, &device)), move |r| {
                let r = r.unwrap_or_default();
                if let Some(t) = r["token"].as_str() {
                    let user = r["user"].as_str().unwrap_or("").to_string();
                    let t = format!("p:{t}");
                    with_server(&b2, &sid, |s| { s["token"] = json!(t); s["user"] = json!(user); });
                }
                push(&b2);
                // the page gets the list back, with the error when there is one
                let mut v = view(&b2);
                if r["error"].is_string() {
                    v["error"] = r["error"].clone();
                    v["needTotp"] = r["needTotp"].clone();
                }
                answer(&b2, &src, id, v);
            });
            true
        }
        "homenet:logout" | "homenet:remove" => {
            let sid = arg_str(a, 0);
            let (url, token) = get(b, &sid).unwrap_or_default();
            let remove = ch == "homenet:remove";
            {
                // forget it here at once; signing out on the server is best effort
                if remove {
                    let mut d = load(b);
                    if let Some(arr) = d["servers"].as_array_mut() {
                        arr.retain(|s| s["id"].as_str() != Some(sid.as_str()));
                    }
                    if d["active"].as_str() == Some(sid.as_str()) {
                        d["active"] = d["servers"][0]["id"].clone();
                        if d["active"].is_null() {
                            d["active"] = json!("");
                        }
                    }
                    save(b, &d);
                } else {
                    with_server(b, &sid, |s| { s["token"] = json!(""); s["user"] = json!(""); });
                }
            }
            if !token.is_empty() {
                std::thread::spawn(move || logout(&url, &token));
            }
            refresh(b);
            answer(b, &src, id, view(b));
            true
        }
        _ => false,
    }
}

fn answer(b: &B, src: &str, id: u64, v: Value) {
    if let Some(view) = view_for(b, src) {
        view.run_js(&format!("window.__res({id},{v});"));
    }
}

// ---------------------------------------------------------------- the local proxy

/// homenet.json holds sign-in tokens: on Linux only the user may read it (Windows: %APPDATA% is already per user).
pub fn write_private(p: &std::path::Path, text: &str) {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p).and_then(|mut f| f.write_all(text.as_bytes()));
    }
    #[cfg(not(unix))]
    let _ = std::fs::write(p, text);
}

fn start_proxy() -> Result<(u16, Arc<Mutex<Option<Cfg>>>), String> {
    let l = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = l.local_addr().map_err(|e| e.to_string())?.port();
    let sh: Arc<Mutex<Option<Cfg>>> = Arc::new(Mutex::new(None));
    let sh2 = sh.clone();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let cfg = sh2.lock().unwrap().clone();
            std::thread::spawn(move || handle(c, cfg));
        }
    });
    Ok((port, sh))
}

fn read_head<S: Read>(s: &mut S) -> Result<(String, Vec<u8>), String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).to_string();
            return Ok((head, buf[end + 4..].to_vec()));
        }
        if buf.len() > 65536 {
            return Err("Unexpected answer from the sync server.".into());
        }
        let n = s.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("The connection closed early.".into());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn bad_gateway(c: &mut TcpStream, msg: &str) {
    let body = format!("Home network tunnel: {msg}");
    let _ = c.write_all(format!("HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
}

fn split_host_port(s: &str, dflt: u16) -> (String, u16) {
    if let Some(rest) = s.strip_prefix('[') {
        if let Some((h, p)) = rest.split_once(']') {
            return (h.to_string(), p.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(dflt));
        }
    }
    match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h.to_string(), p.parse().unwrap_or(dflt)),
        _ => (s.to_string(), dflt),
    }
}

fn handle(mut c: TcpStream, cfg: Option<Cfg>) {
    // without this, small writes on a kept-alive connection wait ~40 ms for the delayed ACK
    let _ = c.set_nodelay(true);
    let _ = c.set_read_timeout(Some(Duration::from_secs(30)));
    let mut first = [0u8; 1];
    if matches!(c.peek(&mut first), Ok(1)) && first[0] == 5 {
        socks5(c, cfg);
        return;
    }
    let Ok((head, rest)) = read_head(&mut c) else { return };
    let _ = c.set_read_timeout(None);
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split(' ');
    let (method, target, version) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or("HTTP/1.1"));
    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = split_host_port(target, 443);
        match open(&cfg, &host, port) {
            Ok((up, left)) => {
                if c.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_ok() {
                    pipe_fixed(c, up, rest, left, false);
                }
            }
            Err(e) => bad_gateway(&mut c, &e),
        }
        return;
    }
    let Some(after) = target.strip_prefix("http://").or_else(|| target.strip_prefix("ws://")) else {
        bad_gateway(&mut c, "only http:// requests can go through this proxy");
        return;
    };
    let (hp, path) = match after.find('/') {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, "/"),
    };
    let (host, port) = split_host_port(hp, 80);
    let headers: Vec<&str> = lines.filter(|l| !l.is_empty()).collect();
    let upgrade = headers.iter().any(|l| l.to_ascii_lowercase().starts_with("upgrade:"));
    let mut out = format!("{method} {path} {version}\r\n");
    for l in &headers {
        let k = l.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
        if k == "proxy-connection" || k == "proxy-authorization" || k == "keep-alive" || (!upgrade && k == "connection") {
            continue;
        }
        out.push_str(l);
        out.push_str("\r\n");
    }
    // one request per connection: the next one may be for another host
    if !upgrade {
        out.push_str("Connection: close\r\n");
    }
    out.push_str("\r\n");
    match open(&cfg, &host, port) {
        Ok((up, left)) => {
            let mut first = out.into_bytes();
            first.extend_from_slice(&rest);
            pipe_fixed(c, up, first, left, true);
        }
        Err(e) => bad_gateway(&mut c, &e),
    }
}

/// A SOCKS5 CONNECT (RFC 1928, no authentication): the same choices as CONNECT in `handle`, as a raw byte pipe.
fn socks5(mut c: TcpStream, cfg: Option<Cfg>) {
    let mut hdr = [0u8; 2];
    if c.read_exact(&mut hdr).is_err() {
        return;
    }
    let mut methods = vec![0u8; hdr[1] as usize];
    if c.read_exact(&mut methods).is_err() {
        return;
    }
    if !methods.contains(&0) {
        let _ = c.write_all(&[5, 0xff]);
        return;
    }
    if c.write_all(&[5, 0]).is_err() {
        return;
    }
    let mut req = [0u8; 4];
    if c.read_exact(&mut req).is_err() || req[0] != 5 {
        return;
    }
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            if c.read_exact(&mut a).is_err() {
                return;
            }
            Ipv4Addr::from(a).to_string()
        }
        3 => {
            let mut n = [0u8; 1];
            if c.read_exact(&mut n).is_err() {
                return;
            }
            let mut name = vec![0u8; n[0] as usize];
            if c.read_exact(&mut name).is_err() {
                return;
            }
            String::from_utf8_lossy(&name).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            if c.read_exact(&mut a).is_err() {
                return;
            }
            std::net::Ipv6Addr::from(a).to_string()
        }
        _ => {
            let _ = c.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]);
            return;
        }
    };
    let mut p = [0u8; 2];
    if c.read_exact(&mut p).is_err() {
        return;
    }
    let port = u16::from_be_bytes(p);
    const OK: [u8; 10] = [5, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    if req[1] != 1 {
        let _ = c.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]);
        return;
    }
    let _ = c.set_read_timeout(None);
    match open(&cfg, &host, port) {
        Ok((up, left)) => {
            if c.write_all(&OK).is_ok() {
                pipe_fixed(c, up, vec![], left, false);
            }
        }
        Err(e) => {
            eprintln!("mbrowser: proxy could not open {host}:{port}: {e}");
            let _ = c.write_all(&[5, 4, 0, 1, 0, 0, 0, 0, 0, 0]);
        }
    }
}

enum Up {
    Plain(TcpStream),
    Tls(Arc<Mutex<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>>, TcpStream),
}

fn connect(host: &str, port: u16) -> Result<TcpStream, String> {
    let addrs: Vec<_> = (host, port).to_socket_addrs().map_err(|_| format!("could not find {host}"))?.collect();
    let mut last = format!("could not find {host}");
    for a in addrs {
        match TcpStream::connect_timeout(&a, Duration::from_secs(15)) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = format!("could not connect to {host}:{port} ({e})"),
        }
    }
    Err(last)
}

/// Home addresses through the tunnel, the rest directly.
fn open(cfg: &Option<Cfg>, host: &str, port: u16) -> Result<(Up, Vec<u8>), String> {
    match cfg {
        Some(c) if is_home(host, &c.ranges) => tunnel(c, host, port),
        _ => connect(host, port).map(|s| (Up::Plain(s), vec![])),
    }
}

#[allow(deprecated)]
fn tls_config() -> Arc<rustls::ClientConfig> {
    static CFG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CFG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let c = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Arc::new(c)
    })
    .clone()
}

/// Opens a raw pipe to host:port on the server's network (`GET /api/tunnel`, answered with 101).
fn tunnel(cfg: &Cfg, host: &str, port: u16) -> Result<(Up, Vec<u8>), String> {
    let (secure, rest) = if let Some(r) = cfg.server.strip_prefix("https://") { (true, r) } else if let Some(r) = cfg.server.strip_prefix("http://") { (false, r) } else { return Err("The sync server address is not valid.".into()) };
    let (hostport, base) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].trim_end_matches('/')),
        None => (rest, ""),
    };
    let (shost, sport) = split_host_port(hostport, if secure { 443 } else { 80 });
    let tcp = connect(&shost, sport).map_err(|e| format!("Could not reach the sync server ({e})."))?;
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(15)));
    let target = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    let req = format!(
        "GET {base}/api/tunnel HTTP/1.1\r\nHost: {hostport}\r\nAuthorization: Bearer {}\r\nX-Device: {}\r\nX-Target: {target}\r\nConnection: Upgrade\r\nUpgrade: mbtunnel\r\n\r\n",
        cfg.token,
        cfg.device.replace(['\r', '\n'], " ")
    );
    if secure {
        let name = rustls::pki_types::ServerName::try_from(shost.clone()).map_err(|_| "The sync server address is not valid.".to_string())?;
        let conn = rustls::ClientConnection::new(tls_config(), name).map_err(|e| e.to_string())?;
        let raw = tcp.try_clone().map_err(|e| e.to_string())?;
        let mut s = rustls::StreamOwned::new(conn, tcp);
        s.write_all(req.as_bytes()).map_err(|e| format!("Could not reach the sync server ({e})."))?;
        let left = upgraded(&mut s)?;
        // short reads from now on, so the writing side gets a turn (see pipe)
        let _ = raw.set_read_timeout(Some(Duration::from_millis(25)));
        Ok((Up::Tls(Arc::new(Mutex::new(s)), raw), left))
    } else {
        let mut s = tcp;
        s.write_all(req.as_bytes()).map_err(|e| format!("Could not reach the sync server ({e})."))?;
        let left = upgraded(&mut s)?;
        let _ = s.set_read_timeout(None);
        Ok((Up::Plain(s), left))
    }
}

/// Reads the server's answer to the tunnel request: the bytes after a 101, or a readable error.
fn upgraded<S: Read>(s: &mut S) -> Result<Vec<u8>, String> {
    let (head, mut rest) = read_head(s).map_err(|e| format!("The sync server did not answer properly ({e})."))?;
    let code: u16 = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    if code == 101 {
        return Ok(rest);
    }
    let len: usize = head.split("\r\n").find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse().ok()).flatten()
    }).unwrap_or(0).min(65536);
    let mut chunk = [0u8; 4096];
    while rest.len() < len {
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => rest.extend_from_slice(&chunk[..n]),
        }
    }
    if code == 401 {
        return Err("The home network sign-in was rejected or has expired. Sign in again under Settings → Home network.".into());
    }
    let j: Value = serde_json::from_slice(&rest).unwrap_or(json!({}));
    Err(j["error"].as_str().map(|s| s.to_string()).unwrap_or(format!("The sync server refused the tunnel (HTTP {code}).")))
}

/// Rewrites the first response head that passes through it to `Connection: close`.
/// A plain-HTTP request is sent upstream with `Connection: close`, and everything after it is a raw pipe, so the
/// browser must not reuse its proxy connection for another request: that one would reach the site itself in proxy
/// form (`GET http://host/...`). Node answers such a request with 400, and a site may still answer
/// `Connection: keep-alive` (SvelteKit's event streams do), which made Dockhand's job polling fail with HTTP 400.
struct HeadFix(Option<Vec<u8>>);

impl HeadFix {
    fn feed(&mut self, d: &[u8]) -> Vec<u8> {
        let Some(buf) = self.0.as_mut() else { return d.to_vec() };
        buf.extend_from_slice(d);
        let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
            if buf.len() > 65536 {
                return self.0.take().unwrap_or_default();
            }
            return vec![];
        };
        let buf = self.0.take().unwrap_or_default();
        fix_response_head(&buf[..end + 4], &buf[end + 4..])
    }
}

fn fix_response_head(head: &[u8], rest: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let status = lines.next().unwrap_or("");
    if status.split(' ').nth(1) == Some("101") {
        let mut out = head.to_vec();
        out.extend_from_slice(rest);
        return out;
    }
    // copy byte for byte (header values may hold non-UTF-8 bytes), leaving out the connection headers
    let mut out = Vec::with_capacity(head.len() + rest.len() + 20);
    let mut pos = 0;
    for (i, line) in head[..head.len() - 2].split(|&b| b == b'\n').enumerate() {
        let full = &head[pos..pos + line.len() + 1];
        pos += line.len() + 1;
        if i > 0 {
            let name = line.split(|&b| b == b':').next().unwrap_or(b"").trim_ascii().to_ascii_lowercase();
            if name.is_empty() || name == b"connection" || name == b"keep-alive" || name == b"proxy-connection" {
                continue;
            }
        }
        out.extend_from_slice(full);
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out.extend_from_slice(rest);
    out
}

/// Copies both ways until either side closes, then closes both. With `fix` the response head is rewritten by `HeadFix`.
fn pipe_fixed(mut c: TcpStream, up: Up, to_up: Vec<u8>, mut to_client: Vec<u8>, fix: bool) {
    let mut hf = HeadFix(fix.then(Vec::new));
    if fix {
        to_client = hf.feed(&to_client);
    }
    if !to_client.is_empty() && c.write_all(&to_client).is_err() {
        return;
    }
    let Ok(mut c_read) = c.try_clone() else { return };
    match up {
        Up::Plain(mut u) => {
            if !to_up.is_empty() && u.write_all(&to_up).is_err() {
                return;
            }
            let Ok(mut u_write) = u.try_clone() else { return };
            let (c2, u2) = (c.try_clone(), u.try_clone());
            let t = std::thread::spawn(move || {
                let _ = std::io::copy(&mut c_read, &mut u_write);
                let _ = u_write.shutdown(Shutdown::Both);
                if let Ok(c2) = c2 { let _ = c2.shutdown(Shutdown::Both); }
            });
            let mut buf = vec![0u8; 16384];
            loop {
                let n = match u.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let out = hf.feed(&buf[..n]);
                if !out.is_empty() && c.write_all(&out).is_err() {
                    break;
                }
            }
            let _ = c.shutdown(Shutdown::Both);
            if let Ok(u2) = u2 { let _ = u2.shutdown(Shutdown::Both); }
            let _ = t.join();
        }
        Up::Tls(s, raw) => {
            {
                let mut g = s.lock().unwrap();
                if !to_up.is_empty() && (g.write_all(&to_up).is_err() || g.flush().is_err()) {
                    return;
                }
            }
            let want = Arc::new(AtomicBool::new(false));
            let (s2, w2) = (s.clone(), want.clone());
            let raw2 = raw.try_clone();
            let c2 = c.try_clone();
            let t = std::thread::spawn(move || {
                let mut buf = vec![0u8; 16384];
                loop {
                    let n = match c_read.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    w2.store(true, Ordering::SeqCst);
                    let ok = {
                        let mut g = s2.lock().unwrap();
                        w2.store(false, Ordering::SeqCst);
                        g.write_all(&buf[..n]).is_ok() && g.flush().is_ok()
                    };
                    if !ok {
                        break;
                    }
                }
                if let Ok(r) = raw2 { let _ = r.shutdown(Shutdown::Both); }
                if let Ok(c2) = c2 { let _ = c2.shutdown(Shutdown::Both); }
            });
            let mut buf = vec![0u8; 16384];
            loop {
                if want.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let r = s.lock().unwrap().read(&mut buf);
                match r {
                    Ok(0) => break,
                    Ok(n) => {
                        let out = hf.feed(&buf[..n]);
                        if !out.is_empty() && c.write_all(&out).is_err() {
                            break;
                        }
                    }
                    Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted) => continue,
                    Err(_) => break,
                }
            }
            let _ = c.shutdown(Shutdown::Both);
            let _ = raw.shutdown(Shutdown::Both);
            let _ = t.join();
        }
    }
}

// ---------------------------------------------------------------- which addresses are "home"

const DEFAULT_NETS: [(u32, u32); 3] = [(0x0a00_0000, 0xff00_0000), (0xac10_0000, 0xfff0_0000), (0xc0a8_0000, 0xffff_0000)];

/// The custom list: one entry per line (or comma-separated): 192.168.1.0/24, 10.0.0.5, nas.example.com or .lan
fn parse_ranges(text: &str) -> (Vec<(u32, u32)>, Vec<String>) {
    let (mut nets, mut names) = (vec![], vec![]);
    for raw in text.split(['\n', ',', ';']) {
        let t = raw.trim().to_lowercase();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let (ip, bits) = match t.split_once('/') {
            Some((a, b)) => (a.to_string(), b.parse::<u32>().ok()),
            None => (t.clone(), Some(32)),
        };
        if let (Ok(a), Some(bits)) = (ip.parse::<Ipv4Addr>(), bits) {
            if bits <= 32 {
                let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
                nets.push((u32::from(a) & mask, mask));
            }
            continue;
        }
        if t.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) {
            names.push(t);
        }
    }
    (nets, names)
}

/// Whether a page address is on the home network (same rules as the PAC script, custom ranges included).
/// Background-tab suspension (idle.rs) leaves such pages running: they are dashboards and consoles (Dockhand,
/// Jellyfin...) whose live update streams a suspended page drops.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn looks_home(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else { return false };
    let hp = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hp = hp.rsplit_once('@').map(|x| x.1).unwrap_or(hp);
    let (host, _) = split_host_port(hp, 0);
    RANGES.with(|r| is_home(&host, &r.borrow()))
}

fn is_home(host: &str, ranges: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']').to_lowercase();
    if h == "localhost" || h.starts_with("127.") || h == "::1" {
        return false;
    }
    let (nets, names) = parse_ranges(ranges);
    if let Ok(ip) = h.parse::<Ipv4Addr>() {
        let ip = u32::from(ip);
        let use_nets: &[(u32, u32)] = if nets.is_empty() { &DEFAULT_NETS } else { &nets };
        return use_nets.iter().any(|(n, m)| ip & m == *n);
    }
    if h.contains(':') {
        return false;
    }
    if names.iter().any(|n| if n.starts_with('.') { h.ends_with(n.as_str()) } else { &h == n }) {
        return true;
    }
    !h.contains('.') || [".local", ".lan", ".home", ".home.arpa", ".internal"].iter().any(|s| h.ends_with(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn response_head_fix() {
        let mut f = HeadFix(Some(vec![]));
        assert!(f.feed(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConn").is_empty());
        let out = f.feed(b"ection: keep-alive\r\nKeep-Alive: timeout=5\r\nX-A: \xe9\r\n\r\ndata: 1\n\n");
        assert_eq!(out, b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nX-A: \xe9\r\nConnection: close\r\n\r\ndata: 1\n\n".to_vec());
        assert_eq!(f.feed(b"more"), b"more".to_vec());
        let mut f = HeadFix(Some(vec![]));
        let up = b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n\x81";
        assert_eq!(f.feed(up), up.to_vec());
    }

    #[test]
    fn home_rules() {
        assert!(looks_home("http://192.168.0.12:3000/stacks"));
        assert!(looks_home("http://nas.lan/"));
        assert!(!looks_home("https://turbo.kkcomputing.ie/console"));
        assert!(!looks_home("http://mbrowser.start/"));
        assert!(!looks_home("about:blank"));
        assert!(is_home("192.168.1.1", ""));
        assert!(is_home("10.2.3.4", ""));
        assert!(!is_home("8.8.8.8", ""));
        assert!(!is_home("127.0.0.1", ""));
        assert!(is_home("router.lan", ""));
        assert!(is_home("nas", ""));
        assert!(!is_home("example.com", ""));
        assert!(is_home("192.0.2.2", "192.0.2.0/24"));
        assert!(!is_home("192.168.1.1", "192.0.2.0/24"));
        assert!(is_home("nas.example.com", "nas.example.com\n.corp.io"));
        assert!(is_home("a.corp.io", "nas.example.com\n.corp.io"));
        assert_eq!(split_host_port("[::1]:8080", 1), ("::1".to_string(), 8080));
        assert_eq!(split_host_port("a.b:99", 1), ("a.b".to_string(), 99));
    }
}


/// The local proxy for a download of `host` when it is a home address (mbrowser's own downloader, dl.rs).
pub fn proxy_for(host: &str) -> Option<String> {
    let port = proxy_port()?;
    RANGES.with(|r| is_home(host, &r.borrow())).then(|| format!("127.0.0.1:{port}"))
}
