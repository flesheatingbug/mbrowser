//! Speed dial pictures: page thumbnails (my://thumb/x?u=…) and big site icons (my://dialicon?u=…).
//! Thumbnails are taken while a dial's page is the visible tab (at most every 6 hours), or on
//! "Refresh thumbnails" from a hidden view. Same rules as main.js (maybeThumb, captureThumbBg, fetchDialIcon).

use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

thread_local! {
    static TAKEN: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
    static QUEUE: RefCell<(Vec<String>, bool)> = const { RefCell::new((Vec::new(), false)) };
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

fn query_u(uri: &str) -> String {
    let q = uri.split_once('?').map(|x| x.1).unwrap_or("");
    for part in q.split('&') {
        if let Some(v) = part.strip_prefix("u=") {
            return glib::Uri::unescape_string(v, None::<&str>).map(|s| s.to_string()).unwrap_or_default();
        }
    }
    String::new()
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

/// Turn a page picture into a 480 px wide JPEG.
fn to_jpeg(t: &gdk::Texture) -> Option<Vec<u8>> {
    let png = t.save_to_png_bytes();
    let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png).ok()?;
    let w = 480u32;
    let h = ((img.height() as f64) * (w as f64) / (img.width().max(1) as f64)).round().max(1.0) as u32;
    let small = img.resize_exact(w, h, image::imageops::FilterType::Triangle).to_rgb8();
    let mut out = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80).encode_image(&small).ok()?;
    Some(out.into_inner())
}

fn capture(b: &B, view: &WebView, url: &str, done: impl FnOnce(bool) + 'static) {
    let Some(k) = key(url) else { return done(false) };
    let f = file(b, &k);
    let b = b.clone();
    view.snapshot(webkit6::SnapshotRegion::Visible, webkit6::SnapshotOptions::NONE, None::<&gio::Cancellable>, move |r| {
        let ok = match r.ok().as_ref().and_then(to_jpeg) {
            Some(j) => {
                let _ = std::fs::create_dir_all(f.parent().unwrap());
                std::fs::write(&f, j).is_ok()
            }
            None => false,
        };
        if ok {
            TAKEN.with(|t| t.borrow_mut().insert(k, now_ms()));
        }
        let _ = &b;
        done(ok);
    });
}

/// A page finished loading in a tab: if it is a speed dial and the tab is in view, take its picture.
pub fn page_loaded(b: &B, tab: u32) {
    let Some((view, url, private)) = b.borrow().tabs.iter().find(|t| t.id == tab).map(|t| (t.view.clone(), t.url.clone(), t.private)) else { return };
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
        let still = b.borrow().wins.iter().any(|w| w.active == tab) && b.borrow().tabs.iter().any(|t| t.id == tab && key(&t.url).as_deref() == Some(k.as_str()));
        if still {
            capture(&b, &view, &url, |_| {});
        }
    });
}

/// thumb:refresh: drop the old pictures and take new ones, one page at a time.
pub fn refresh(b: &B, urls: &[Value]) -> Value {
    let list: Vec<String> = urls.iter().filter_map(|u| u.as_str()).filter(|u| is_web(u)).take(15).map(String::from).collect();
    for u in &list {
        if let Some(k) = key(u) {
            TAKEN.with(|t| t.borrow_mut().remove(&k));
            let _ = std::fs::remove_file(file(b, &k));
        }
    }
    let start = QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        for u in list {
            if !q.0.contains(&u) {
                q.0.push(u);
            }
        }
        !std::mem::replace(&mut q.1, true)
    });
    if start {
        next(b);
    }
    json!(true)
}

fn next(b: &B) {
    let Some(url) = QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        if q.0.is_empty() {
            q.1 = false;
            None
        } else {
            Some(q.0.remove(0))
        }
    }) else { return };
    let b2 = b.clone();
    let go_on = move |_| {
        let b = b2.clone();
        glib::timeout_add_local_once(Duration::from_millis(200), move || next(&b));
    };
    // a tab already showing it gives the best picture
    let open = {
        let br = b.borrow();
        let k = key(&url);
        br.tabs.iter().find(|t| !t.private && key(&t.url) == k && br.wins.iter().any(|w| w.active == t.id)).map(|t| t.view.clone())
    };
    if let Some(v) = open {
        capture(b, &v, &url, go_on);
        return;
    }
    // otherwise load it in a hidden view inside the window (invisible, takes no clicks)
    let (ctx, ns, over) = {
        let br = b.borrow();
        (br.ctx.clone(), br.ns.clone(), br.ui.over.clone())
    };
    let view = WebView::builder().web_context(&ctx).network_session(&ns).build();
    view.set_size_request(1280, 800);
    view.set_halign(gtk::Align::Start);
    view.set_valign(gtk::Align::Start);
    view.set_can_target(false);
    view.set_can_focus(false);
    view.set_opacity(0.0);
    if let Some(s) = WebViewExt::settings(&view) {
        s.set_media_playback_requires_user_gesture(true);
    }
    view.set_is_muted(true);
    over.add_overlay(&view);
    let fin: Rc<RefCell<Option<Box<dyn FnOnce(bool)>>>> = Rc::new(RefCell::new(Some(Box::new(go_on))));
    let gen = Rc::new(std::cell::Cell::new(0u32));
    let close = {
        let (view, over, fin) = (view.clone(), over.clone(), fin.clone());
        move |ok: bool| {
            if let Some(f) = fin.borrow_mut().take() {
                over.remove_overlay(&view);
                view.try_close();
                f(ok);
            }
        }
    };
    let close = Rc::new(close);
    {
        let (b, close, gen, url) = (b.clone(), close.clone(), gen.clone(), url.clone());
        // redirects finish more than once: wait for the page to settle
        view.connect_load_changed(move |v, ev| {
            if ev != LoadEvent::Finished {
                return;
            }
            gen.set(gen.get() + 1);
            let g = gen.get();
            let (b, v, close, gen, url) = (b.clone(), v.clone(), close.clone(), gen.clone(), url.clone());
            glib::timeout_add_local_once(Duration::from_secs(5), move || {
                if gen.get() != g {
                    return;
                }
                let c = close.clone();
                capture(&b, &v, &url, move |ok| c(ok));
            });
        });
    }
    {
        let close = close.clone();
        view.connect_load_failed(move |_, _, _, e| {
            if !e.matches(webkit6::NetworkError::Cancelled) {
                close(false);
            }
            false
        });
    }
    {
        let close = close.clone();
        glib::timeout_add_local_once(Duration::from_secs(25), move || close(false));
    }
    view.load_uri(&url);
}

// ---------------------------------------------------------------- big site icons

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
        if let Ok(r) = agent.get(&u).set("user-agent", "Mozilla/5.0 (X11; Linux x86_64) mbrowser").call() {
            let mut d = vec![];
            use std::io::Read;
            if r.into_reader().take(1 << 20).read_to_end(&mut d).is_ok() && d.len() > 100 && (wallpaper::sniff(&d).is_some() || d.starts_with(&[0, 0, 1, 0])) {
                return Some(d);
            }
        }
    }
    None
}

/// my://dialicon?u=<page>: answered when the icon is here (cached, or fetched on a thread).
pub fn dialicon(b: &B, req: &webkit6::URISchemeRequest, uri: &str) {
    let target = query_u(uri);
    let host = favicons::host_for(&target);
    let known = !host.is_empty() && data::dial_urls(&b.borrow()).iter().any(|u| favicons::host_for(u) == host);
    let f = icon_file(b, &host);
    let none = f.with_extension("bin.none");
    let fresh_none = std::fs::metadata(&none).ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() < 86400);
    if !known || fresh_none {
        return finish(req, None);
    }
    if let Ok(d) = std::fs::read(&f) {
        return finish(req, Some(d));
    }
    let (tx, rx) = std::sync::mpsc::channel::<Option<Vec<u8>>>();
    std::thread::spawn(move || {
        let _ = tx.send(fetch_icon(&host));
    });
    let req = req.clone();
    glib::timeout_add_local(Duration::from_millis(120), move || match rx.try_recv() {
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(_) => {
            finish(&req, None);
            glib::ControlFlow::Break
        }
        Ok(d) => {
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            match &d {
                Some(d) => { let _ = std::fs::write(&f, d); }
                None => { let _ = std::fs::write(&none, b""); }
            }
            finish(&req, d);
            glib::ControlFlow::Break
        }
    });
}

fn finish(req: &webkit6::URISchemeRequest, d: Option<Vec<u8>>) {
    match d {
        Some(d) => {
            let mime = wallpaper::sniff(&d).unwrap_or("image/x-icon");
            let len = d.len() as i64;
            let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(d));
            let resp = webkit6::URISchemeResponse::new(&stream, len);
            resp.set_content_type(mime);
            let h = webkit6::soup::MessageHeaders::new(webkit6::soup::MessageHeadersType::Response);
            h.append("Access-Control-Allow-Origin", "*");
            h.append("Cache-Control", "max-age=3600");
            resp.set_http_headers(h);
            req.finish_with_response(&resp);
        }
        None => {
            let stream = gio::MemoryInputStream::new();
            let resp = webkit6::URISchemeResponse::new(&stream, 0);
            resp.set_status(404, Some("Not found"));
            let h = webkit6::soup::MessageHeaders::new(webkit6::soup::MessageHeadersType::Response);
            h.append("Access-Control-Allow-Origin", "*");
            resp.set_http_headers(h);
            req.finish_with_response(&resp);
        }
    }
}
