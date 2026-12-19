//! "Connect like Firefox on these sites" (`general.firefoxNetSites`, one host per line).
//!
//! Some sites' bot checks judge the encrypted connection itself (TLS and HTTP/2 fingerprints), and WebKitGTK's
//! (GnuTLS / libsoup) matches no mainstream browser, whatever the user agent says. One live video site handed this
//! browser viewing tokens that its video servers then refused for every identity, while Chromium browsers played.
//!
//! For the listed hosts the local proxy (the one home network mode uses, see homenet.rs) answers the CONNECT
//! itself: WebKit talks TLS to us with a self-signed certificate made for that host at start (and allowed for that
//! host only, with `allow_tls_certificate_for_host`), and every request is sent on with wreq, which reproduces
//! Firefox's TLS and HTTP/2 handshakes (BoringSSL). Requests and answers pass through unchanged otherwise:
//! WebKit's own headers and cookies go out, Set-Cookie and compressed bodies come back as they are, redirects are
//! left to WebKit. Other hosts are not touched. The page gets the Firefox identity on those hosts, so the user
//! agent matches the handshake.

use super::*;
use bytes::Bytes;
use futures_util::TryStreamExt;
use http_body_util::{combinators::BoxBody, BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// The Firefox version whose handshake wreq reproduces; ctxmenu's Firefox identity says the same version.
pub const FIREFOX_UA: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:151.0) Gecko/20100101 Firefox/151.0";

static HOSTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static LEAVES: OnceLock<Mutex<HashMap<String, Arc<tokio_rustls::rustls::ServerConfig>>>> = OnceLock::new();
static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
static CLIENT: OnceLock<wreq::Client> = OnceLock::new();

/// The hosts of the setting: "example.com", "https://example.com/x" and "www.example.com" all mean both
/// example.com and www.example.com.
pub fn parse_sites(text: &str) -> Vec<String> {
    let mut out = vec![];
    for line in text.lines() {
        let l = line.trim().to_lowercase();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let l = l.split("://").last().unwrap_or("");
        let h = l.split(['/', '?', '#', ':']).next().unwrap_or("").trim_start_matches("*.").trim_start_matches('.');
        if h.is_empty() || !h.contains('.') || !h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
            continue;
        }
        let bare = h.trim_start_matches("www.").to_string();
        for x in [bare.clone(), format!("www.{bare}")] {
            if !out.contains(&x) {
                out.push(x);
            }
        }
    }
    out
}

/// Is this host one of the listed ones?
pub fn wants(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_lowercase();
    HOSTS.lock().map(|v| v.iter().any(|x| *x == h)).unwrap_or(false)
}

pub fn any() -> bool {
    HOSTS.lock().map(|v| !v.is_empty()).unwrap_or(false)
}

/// At start: read the setting, make a certificate for each host and let both network sessions accept it for that
/// host. A changed list takes effect after a restart (the settings page offers one).
pub fn init(b: &B) {
    let hosts = parse_sites(&s_str(&b.borrow().settings, "general.firefoxNetSites"));
    let mut leaves = HashMap::new();
    let (ns, pns) = {
        let br = b.borrow();
        (br.ns.clone(), br.pns.clone())
    };
    for h in &hosts {
        match leaf(h) {
            Ok((cfg, pem)) => {
                if let Ok(c) = gio::TlsCertificate::from_pem(&pem) {
                    for s in [&ns, &pns] {
                        s.allow_tls_certificate_for_host(&c, h);
                    }
                }
                leaves.insert(h.clone(), cfg);
            }
            Err(e) => eprintln!("mbrowser: no certificate for {h}: {e}"),
        }
    }
    *HOSTS.lock().unwrap() = leaves.keys().cloned().collect();
    let _ = LEAVES.set(Mutex::new(HashMap::new()));
    if let Some(l) = LEAVES.get() {
        *l.lock().unwrap() = leaves;
    }
}

/// The list was edited (settings page): sites taken off it go into `general.firefoxNetRemoved`, so the automatic
/// switch does not put them back; a site typed in again leaves that list.
pub fn list_edited(b: &B, new: &str) {
    let (old, removed) = {
        let br = b.borrow();
        (s_str(&br.settings, "general.firefoxNetSites"), s_str(&br.settings, "general.firefoxNetRemoved"))
    };
    let (old, now) = (parse_sites(&old), parse_sites(new));
    let mut gone: Vec<String> = parse_sites(&removed).into_iter().filter(|h| !h.starts_with("www.") && !now.contains(h)).collect();
    for h in old {
        if !h.starts_with("www.") && !now.contains(&h) && !gone.contains(&h) {
            gone.push(h);
        }
    }
    let text = gone.join("\n");
    if text != removed {
        let mut br = b.borrow_mut();
        set_path(&mut br.settings, "general.firefoxNetRemoved", json!(text));
    }
}

/// Automatic switch (`general.firefoxNetAuto`, on unless set to false): a page whose video playlist or segment
/// request was refused (401/403, see AUTO_JS in main.rs) gets its site added to the list while the browser runs,
/// and the tab reloads once. The site is also written into the setting, so it stays on the list (and can be
/// removed there). True when the site was added now.
pub fn auto_add(b: &B, host: &str) -> bool {
    if !s_bool(&b.borrow().settings, "general.firefoxNetAuto", true) {
        return false;
    }
    let bare = host.trim_end_matches('.').to_lowercase();
    let bare = bare.trim_start_matches("www.").to_string();
    if bare.is_empty() || !bare.contains('.') || wants(&bare) {
        return false;
    }
    // a site the user took off the list stays off
    if parse_sites(&s_str(&b.borrow().settings, "general.firefoxNetRemoved")).contains(&bare) {
        return false;
    }
    let (ns, pns) = {
        let br = b.borrow();
        (br.ns.clone(), br.pns.clone())
    };
    let _ = LEAVES.set(Mutex::new(HashMap::new()));
    for h in [bare.clone(), format!("www.{bare}")] {
        match leaf(&h) {
            Ok((cfg, pem)) => {
                if let Ok(c) = gio::TlsCertificate::from_pem(&pem) {
                    for s in [&ns, &pns] {
                        s.allow_tls_certificate_for_host(&c, &h);
                    }
                }
                if let Some(l) = LEAVES.get() {
                    l.lock().unwrap().insert(h.clone(), cfg);
                }
                HOSTS.lock().unwrap().push(h);
            }
            Err(e) => {
                eprintln!("mbrowser: no certificate for {h}: {e}");
                return false;
            }
        }
    }
    crate::homenet::init_local(b);
    let mut list = s_str(&b.borrow().settings, "general.firefoxNetSites");
    if !list.is_empty() && !list.ends_with('\n') {
        list.push('\n');
    }
    list.push_str(&bare);
    data::apply_setting(b, "general.firefoxNetSites", json!(list));
    if std::env::var_os("MB_NETLOG").is_some() {
        println!("MBNET firefox-net auto-added {bare}");
    }
    true
}

#[allow(deprecated)]
/// A self-signed certificate for `host` (new every start) and the TLS server setup that presents it.
fn leaf(host: &str) -> Result<(Arc<tokio_rustls::rustls::ServerConfig>, String), String> {
    use tokio_rustls::rustls;
    let key = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
    let mut params = rcgen::CertificateParams::new(vec![host.to_string()]).map_err(|e| e.to_string())?;
    params.distinguished_name.push(rcgen::DnType::CommonName, host);
    let cert = params.self_signed(&key).map_err(|e| e.to_string())?;
    let der = rustls::pki_types::CertificateDer::from(cert.der().to_vec());
    let kder = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()));
    let mut cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![der], kder)
        .map_err(|e| e.to_string())?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((Arc::new(cfg), cert.pem()))
}

fn runtime() -> &'static tokio::runtime::Runtime {
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime"))
}

/// Trusted roots for the far side: the system's bundle (SSL_CERT_FILE, else the usual distribution paths), so a
/// company or local CA the system trusts works here too; wreq's built-in roots when none is found.
fn client() -> &'static wreq::Client {
    CLIENT.get_or_init(|| {
        let emu = wreq_util::Emulation::builder().profile(wreq_util::Profile::Firefox151).platform(wreq_util::Platform::Linux).build();
        let mut cb = wreq::Client::builder().emulation(emu).redirect(wreq::redirect::Policy::none());
        let paths = [
            std::env::var("SSL_CERT_FILE").unwrap_or_default(),
            "/etc/ssl/certs/ca-certificates.crt".into(),
            "/etc/pki/tls/certs/ca-bundle.crt".into(),
            "/etc/ssl/ca-bundle.pem".into(),
            "/etc/ssl/cert.pem".into(),
        ];
        if let Some(store) = paths.iter().filter(|p| !p.is_empty()).find_map(|p| std::fs::read(p).ok()).and_then(|pem| wreq::tls::trust::CertStore::from_pem_stack(&pem).ok()) {
            cb = cb.tls_cert_store(store);
        }
        cb.build().expect("wreq client")
    })
}

/// Serve a CONNECT to a listed host (the proxy has already answered 200). Runs on the proxy's thread for this
/// connection until WebKit closes it.
pub fn serve(c: std::net::TcpStream, host: String) {
    let Some(cfg) = LEAVES.get().and_then(|l| l.lock().ok()?.get(&host).cloned()) else { return };
    let rt = runtime();
    rt.block_on(async move {
        let _ = c.set_nonblocking(true);
        let Ok(tcp) = tokio::net::TcpStream::from_std(c) else { return };
        let Ok(tls) = tokio_rustls::TlsAcceptor::from(cfg).accept(tcp).await else { return };
        let h = host.clone();
        let svc = hyper::service::service_fn(move |req| forward(h.clone(), req));
        let _ = hyper::server::conn::http1::Builder::new().serve_connection(hyper_util::rt::TokioIo::new(tls), svc).await;
    });
}

type Body = BoxBody<Bytes, std::io::Error>;

fn text(code: u16, msg: &str) -> hyper::Response<Body> {
    let mut r = hyper::Response::new(Full::new(Bytes::from(msg.to_string())).map_err(|e| match e {}).boxed());
    *r.status_mut() = hyper::StatusCode::from_u16(code).unwrap_or(hyper::StatusCode::BAD_GATEWAY);
    r.headers_mut().insert("content-type", hyper::header::HeaderValue::from_static("text/plain; charset=utf-8"));
    r
}

const HOP: &[&str] = &["connection", "keep-alive", "proxy-connection", "proxy-authorization", "proxy-authenticate", "te", "trailer", "transfer-encoding", "upgrade", "host"];

async fn forward(host: String, req: hyper::Request<Incoming>) -> Result<hyper::Response<Body>, std::convert::Infallible> {
    let (parts, body) = req.into_parts();
    if parts.headers.contains_key(hyper::header::UPGRADE) {
        // WebSockets on a listed host are not carried (yet)
        return Ok(text(501, "mbrowser: WebSocket connections are not supported for sites in \"Connect like Firefox\"."));
    }
    let body = match body.collect().await {
        Ok(b) => b.to_bytes(),
        Err(e) => return Ok(text(400, &format!("mbrowser: could not read the request ({e})"))),
    };
    let path = parts.uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
    let url = format!("https://{host}{path}");
    let Ok(method) = wreq::Method::from_bytes(parts.method.as_str().as_bytes()) else { return Ok(text(400, "mbrowser: bad method")) };
    let mut rb = client().request(method, &url);
    for (k, v) in parts.headers.iter() {
        if HOP.contains(&k.as_str()) {
            continue;
        }
        rb = rb.header(k.as_str(), v.as_bytes());
    }
    if !body.is_empty() {
        rb = rb.body(body);
    }
    let t0 = std::time::Instant::now();
    let r = match rb.send().await {
        Ok(r) => r,
        Err(e) => {
            if std::env::var_os("MB_NETLOG").is_some() {
                println!("MBNET firefox-net {} {} -> error {e}", parts.method, url.split('?').next().unwrap_or(""));
            }
            return Ok(text(502, &format!("mbrowser could not reach {host}: {e}")));
        }
    };
    if std::env::var_os("MB_NETLOG").is_some() {
        println!("MBNET firefox-net {} {} -> {} {:?} {}ms", parts.method, url.split('?').next().unwrap_or(""), r.status().as_u16(), r.version(), t0.elapsed().as_millis());
    }
    let mut out = hyper::Response::builder().status(r.status().as_u16());
    for (k, v) in r.headers().iter() {
        let k = k.as_str();
        // alt-svc would only point WebKit at HTTP/3, which it does not use through a proxy anyway
        if HOP.contains(&k) || k == "alt-svc" {
            continue;
        }
        out = out.header(k, v.as_bytes());
    }
    let stream = r.bytes_stream().map_ok(Frame::data).map_err(|e| std::io::Error::other(e.to_string()));
    Ok(out.body(BodyExt::boxed(StreamBody::new(stream))).unwrap_or_else(|_| text(502, "mbrowser: bad answer")))
}
