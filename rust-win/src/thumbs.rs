//! Speed dial pictures: page thumbnails (my://thumb/x?u=…) and big site icons (my://dialicon?u=…).
//! Same files and rules as the GTK4 port (thumbs.rs) and main.js: a thumbnail is taken 2.5 s after a dial's
//! page loads in the visible tab (at most every 6 hours); WebView2's CapturePreview takes the picture.

use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

thread_local! {
    static TAKEN: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
}

/// The cache key of a page: host without www., path without trailing slashes, query.
pub fn key(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let rest = rest.split('#').next().unwrap_or("");
    let (hp, q) = match rest.find('?') { Some(i) => (&rest[..i], &rest[i..]), None => (rest, "") };
    let (host, path) = match hp.find('/') { Some(i) => (&hp[..i], &hp[i..]), None => (hp, "") };
    let norm = format!("{}{}{}", host.trim_start_matches("www.").to_lowercase(), path.trim_end_matches('/'), q);
    let h = Sha256::digest(norm.as_bytes());
    Some(h.iter().take(10).map(|b| format!("{b:02x}")).collect())
}

fn file(b: &B, k: &str) -> PathBuf {
    b.borrow().data.join("thumbs").join(format!("{k}.jpg"))
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn query_u(uri: &str) -> String {
    let q = uri.split_once('?').map(|x| x.1).unwrap_or("");
    q.split('&').find_map(|p| p.strip_prefix("u=")).map(unescape).unwrap_or_default()
}

/// my://thumb/x?u=<page>
pub fn serve_thumb(b: &B, uri: &str) -> Option<Vec<u8>> {
    let k = key(&query_u(uri))?;
    std::fs::read(file(b, &k)).ok()
}

fn is_dial(b: &B, url: &str) -> bool {
    let Some(k) = key(url) else { return false };
    data::dial_urls(&b.borrow()).iter().any(|u| key(u).as_deref() == Some(k.as_str()))
}

/// A page picture as a 480 px wide JPEG.
#[allow(dead_code)]
fn small_jpeg(d: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(d).ok()?;
    let w = 480u32;
    let h = ((img.height() as f64) * (w as f64) / (img.width().max(1) as f64)).round().max(1.0) as u32;
    let small = img.resize_exact(w, h, image::imageops::FilterType::Triangle).to_rgb8();
    let mut out = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80).encode_image(&small).ok()?;
    Some(out.into_inner())
}

/// A page finished loading in a tab: if it is a speed dial and the tab is in view, take its picture.
pub fn page_loaded(b: &B, tab: u32) {
    let Some((url, private)) = b.borrow().tabs.iter().find(|t| t.id == tab).map(|t| (t.url.clone(), t.private)) else { return };
    if private || !is_dial(b, &url) {
        return;
    }
    let Some(k) = key(&url) else { return };
    let last = TAKEN.with(|t| t.borrow().get(&k).copied()).unwrap_or_else(|| {
        std::fs::metadata(file(b, &k)).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)
    });
    if now_ms().saturating_sub(last) < 6 * 3600 * 1000 {
        return;
    }
    let b = b.clone();
    glib::timeout_add_local_once(Duration::from_millis(2500), move || {
        let view = {
            let br = b.borrow();
            br.tabs.iter().find(|t| t.id == tab && br.active == tab && key(&t.url).as_deref() == Some(k.as_str())).and_then(|t| t.view.clone())
        };
        if let Some(v) = view {
            if !lock::is_locked() && b.borrow().mode.is_none() {
                let f = file(&b, &k);
                capture(&v, f);
                TAKEN.with(|t| t.borrow_mut().insert(k, now_ms()));
            }
        }
    });
}

#[cfg(windows)]
fn capture(v: &wry::WebView, f: PathBuf) {
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG;
    use webview2_com::CapturePreviewCompletedHandler;
    use windows::Win32::System::Com::STREAM_SEEK_SET;
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use wry::WebViewExtWindows;
    unsafe {
        let Ok(core) = v.controller().CoreWebView2() else { return };
        let Some(stream) = SHCreateMemStream(None) else { return };
        let s2 = stream.clone();
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |r| {
            if r.is_ok() {
                let _ = s2.Seek(0, STREAM_SEEK_SET, None);
                let mut data = Vec::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let mut n = 0u32;
                    let hr = s2.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut n));
                    if hr.is_err() || n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n as usize]);
                }
                if let Some(j) = small_jpeg(&data) {
                    let _ = std::fs::create_dir_all(f.parent().unwrap());
                    let _ = std::fs::write(&f, j);
                }
            }
            Ok(())
        }));
        let _ = core.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG, &stream, &handler);
    }
}

/// Linux test builds: no picture (wry has no snapshot there).
#[cfg(not(windows))]
fn capture(_v: &wry::WebView, _f: PathBuf) {}

/// thumb:refresh: forget the old pictures, so each is taken again on the next visit.
pub fn refresh(b: &B, urls: &[Value]) -> Value {
    for u in urls.iter().filter_map(|u| u.as_str()) {
        if let Some(k) = key(u) {
            TAKEN.with(|t| t.borrow_mut().remove(&k));
            let _ = std::fs::remove_file(file(b, &k));
        }
    }
    json!(true)
}

// ---------------------------------------------------------------- big site icons

fn host_for(url: &str) -> String {
    host_of(url).split(':').next().unwrap_or("").to_lowercase()
}

fn icon_file(b: &B, host: &str) -> PathBuf {
    b.borrow().data.join("dialicons").join(format!("{}.bin", host.replace(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'), "_")))
}

fn fetch_icon(host: &str) -> Option<Vec<u8>> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(7)).build();
    // the biggest first: touch icons, then Google's 128 px icon service, then favicon.ico
    let cands = [
        format!("https://{host}/apple-touch-icon.png"),
        format!("https://{host}/apple-touch-icon-precomposed.png"),
        format!("https://www.google.com/s2/favicons?domain={host}&sz=128"),
        format!("https://{host}/favicon.ico"),
        format!("https://icons.duckduckgo.com/ip3/{host}.ico"),
    ];
    for u in cands {
        if let Ok(r) = agent.get(&u).set("user-agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) mbrowser").call() {
            let mut d = vec![];
            use std::io::Read;
            if r.into_reader().take(1 << 20).read_to_end(&mut d).is_ok() && d.len() > 100 && (wallpaper::sniff(&d).is_some() || d.starts_with(&[0, 0, 1, 0])) {
                return Some(d);
            }
        }
    }
    None
}

fn respond(resp: RequestAsyncResponder, d: Option<Vec<u8>>) {
    let r = match d {
        Some(d) => http::Response::builder()
            .status(200)
            .header("Content-Type", wallpaper::sniff(&d).unwrap_or("image/x-icon"))
            .header("Access-Control-Allow-Origin", "*")
            .header("Cache-Control", "max-age=3600")
            .body(d),
        None => http::Response::builder().status(404).header("Access-Control-Allow-Origin", "*").body(vec![]),
    };
    resp.respond(r.unwrap_or_else(|_| http::Response::new(vec![])));
}

/// my://dialicon?u=<page>: answered when the icon is here (cached, or fetched on a thread).
pub fn dialicon(b: &B, uri: &str, resp: RequestAsyncResponder) {
    let target = query_u(uri);
    let host = host_for(&target);
    let known = !host.is_empty() && data::dial_urls(&b.borrow()).iter().any(|u| host_for(u) == host);
    let f = icon_file(b, &host);
    let none = f.with_extension("bin.none");
    let fresh_none = std::fs::metadata(&none).ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() < 86400);
    if !known || fresh_none {
        return respond(resp, None);
    }
    if let Ok(d) = std::fs::read(&f) {
        return respond(resp, Some(d));
    }
    let (tx, rx) = std::sync::mpsc::channel::<Option<Vec<u8>>>();
    std::thread::spawn(move || {
        let _ = tx.send(fetch_icon(&host));
    });
    let mut resp = Some(resp);
    glib::timeout_add_local(Duration::from_millis(120), move || match rx.try_recv() {
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(_) => {
            if let Some(r) = resp.take() {
                respond(r, None);
            }
            glib::ControlFlow::Break
        }
        Ok(d) => {
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            match &d {
                Some(d) => {
                    let _ = std::fs::write(&f, d);
                }
                None => {
                    let _ = std::fs::write(&none, b"");
                }
            }
            if let Some(r) = resp.take() {
                respond(r, d);
            }
            glib::ControlFlow::Break
        }
    });
}
