//! Icons of search engines (and other sites we have not visited): fetched once from the site's /favicon.ico
//! (DuckDuckGo's icon service if the site has none), kept in <profile>/site-icons, shown as textures.

use super::*;
use std::collections::{HashMap, HashSet};

thread_local! {
    static CACHE: RefCell<HashMap<String, Option<gdk::Texture>>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// The site part of an address ("duckduckgo.com" for "https://duckduckgo.com/?q=%s").
pub fn host_for(url: &str) -> String {
    let h = host_of(url);
    h.split(':').next().unwrap_or("").to_lowercase()
}

fn file(b: &B, host: &str) -> PathBuf {
    b.borrow().data.join("site-icons").join(format!("{host}.img"))
}

fn texture(d: &[u8]) -> Option<gdk::Texture> {
    gdk::Texture::from_bytes(&glib::Bytes::from(d)).ok()
}

/// The icon for this site if we have it; otherwise it is fetched in the background and the window refreshed.
pub fn get(b: &B, host: &str) -> Option<gdk::Texture> {
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return None;
    }
    if let Some(t) = CACHE.with(|c| c.borrow().get(host).cloned()) {
        return t;
    }
    let f = file(b, host);
    if let Ok(d) = std::fs::read(&f) {
        let t = texture(&d);
        CACHE.with(|c| c.borrow_mut().insert(host.to_string(), t.clone()));
        return t;
    }
    if PENDING.with(|p| !p.borrow_mut().insert(host.to_string())) {
        return None;
    }
    let h = host.to_string();
    let (tx, rx) = std::sync::mpsc::channel::<Option<Vec<u8>>>();
    std::thread::spawn(move || {
        let _ = tx.send(fetch(&h));
    });
    let (b, host) = (b.clone(), host.to_string());
    glib::timeout_add_local(Duration::from_millis(150), move || match rx.try_recv() {
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(_) => glib::ControlFlow::Break,
        Ok(d) => {
            PENDING.with(|p| p.borrow_mut().remove(&host));
            let t = d.as_deref().and_then(texture);
            if let (Some(d), Some(_)) = (&d, &t) {
                let f = file(&b, &host);
                let _ = std::fs::create_dir_all(f.parent().unwrap());
                let _ = std::fs::write(f, d);
            }
            CACHE.with(|c| c.borrow_mut().insert(host.clone(), t));
            push(&b);
            glib::ControlFlow::Break
        }
    });
    None
}

fn fetch(host: &str) -> Option<Vec<u8>> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).build();
    for u in [format!("https://{host}/favicon.ico"), format!("https://icons.duckduckgo.com/ip3/{host}.ico")] {
        if let Ok(r) = agent.get(&u).call() {
            let mut d = vec![];
            use std::io::Read;
            if r.into_reader().take(512 * 1024).read_to_end(&mut d).is_ok() && d.len() > 16 && looks_like_image(&d) {
                return Some(d);
            }
        }
    }
    None
}

fn looks_like_image(d: &[u8]) -> bool {
    d.starts_with(&[0, 0, 1, 0]) || wallpaper::sniff(d).is_some() || d.starts_with(b"<svg") || d.starts_with(b"<?xml")
}

/// A small picture of the icon, or None when there is none (yet).
pub fn image(b: &B, host: &str, size: i32) -> Option<gtk::Image> {
    let t = get(b, host)?;
    let i = gtk::Image::from_paintable(Some(&t));
    i.set_pixel_size(size);
    Some(i)
}
