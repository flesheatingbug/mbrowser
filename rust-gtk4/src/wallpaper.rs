//! Start-page wallpapers: your own picture, pictures used before ("saved"), and pictures from the internet
//! (Bing daily pictures, Wikimedia featured photos, Picsum). Same channels and files as main.js:
//! `wallpaper-custom` is the one in use, `wallpapers/s-<sha1:10>.img` the saved ones (40 kept).

use super::*;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use sha2::Digest;

const HOSTS: &[&str] = &["www.bing.com", "picsum.photos", "fastly.picsum.photos", "upload.wikimedia.org", "commons.wikimedia.org"];
const UA: &str = "mbrowser/1.0 (https://github.com/flesheatingbug/mbrowser)";
/// Wikimedia only serves its standard thumbnail widths (others get HTTP 429)
const WIKI_STEPS: &[u32] = &[330, 500, 960, 1280, 1920, 3840];

fn dir(b: &B) -> PathBuf {
    let d = b.borrow().data.join("wallpapers");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn sniff(d: &[u8]) -> Option<&'static str> {
    if d.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if d.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if d.len() > 12 && &d[0..4] == b"RIFF" && &d[8..12] == b"WEBP" {
        Some("image/webp")
    } else if d.starts_with(b"GIF8") {
        Some("image/gif")
    } else {
        None
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 12 && id.starts_with("s-") && id[2..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// my://wallpaper/<id>: the one in use (custom), a saved one, or a built-in one.
pub fn serve(b: &B, root: &std::path::Path, id: &str) -> Option<(Vec<u8>, &'static str)> {
    let p = if valid_id(id) {
        b.borrow().data.join("wallpapers").join(format!("{id}.img"))
    } else if id == "custom" {
        b.borrow().data.join("wallpaper-custom")
    } else if id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        root.join(format!("assets/wallpapers/{id}.jpg"))
    } else {
        return None;
    };
    let d = std::fs::read(p).ok()?;
    let m = sniff(&d).unwrap_or("image/jpeg");
    Some((d, m))
}

/// Keep a picture among the saved ones (newest first, 40 kept).
fn keep(b: &B, data: &[u8]) {
    let hex: String = sha1ish(data);
    let d = dir(b);
    let f = d.join(format!("s-{hex}.img"));
    if f.exists() {
        let _ = std::fs::File::options().append(true).open(&f).and_then(|h| h.set_modified(std::time::SystemTime::now()));
    } else {
        let _ = std::fs::write(&f, data);
    }
    let mut all = saved(b);
    if all.len() > 40 {
        for (id, _) in all.drain(40..) {
            let _ = std::fs::remove_file(d.join(format!("{id}.img")));
        }
    }
}

/// Ten hex characters naming a picture (sha256 here; Electron uses sha1, the names only have to be stable per computer).
fn sha1ish(data: &[u8]) -> String {
    let h = sha2::Sha256::digest(data);
    h.iter().take(5).map(|x| format!("{x:02x}")).collect()
}

fn saved(b: &B) -> Vec<(String, std::time::SystemTime)> {
    let mut v: Vec<(String, std::time::SystemTime)> = std::fs::read_dir(dir(b))
        .map(|r| {
            r.flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    let id = n.strip_suffix(".img")?.to_string();
                    valid_id(&id).then(|| (id, e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH)))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v
}

fn use_picture(b: &B, data: &[u8]) -> Value {
    let f = b.borrow().data.join("wallpaper-custom");
    if let Err(e) = std::fs::write(&f, data) {
        return json!({"error": e.to_string()});
    }
    keep(b, data);
    data::apply_setting(b, "startPage.wallpaper", json!("custom"));
    data::apply_setting(b, "startPage.wallpaperRev", json!(now_ms()));
    json!({"ok": true})
}

fn allowed(u: &str) -> bool {
    u.strip_prefix("https://").and_then(|r| r.split('/').next()).is_some_and(|h| HOSTS.contains(&h))
}

/// The original file behind a Wikimedia thumbnail address (…/thumb/a/ab/Name.jpg/1920px-Name.jpg).
fn wiki_original(u: &str) -> Option<String> {
    let rest = u.strip_prefix("https://upload.wikimedia.org/wikipedia/commons/thumb/")?;
    let (orig, _) = rest.rsplit_once('/')?;
    Some(format!("https://upload.wikimedia.org/wikipedia/commons/{orig}"))
}

fn fetch(u: &str, max: usize) -> Result<Vec<u8>, String> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(25)).build();
    // Wikimedia answers a burst of requests with 429: wait and try again a few times
    let mut tries = 0;
    let r = loop {
        match agent.get(u).set("user-agent", UA).call() {
            Ok(r) => break r,
            Err(ureq::Error::Status(c, _)) if (c == 429 || c == 503) && tries < 3 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(1200 * tries));
            }
            Err(ureq::Error::Status(c, _)) => {
                // a thumbnail size Wikimedia will not make: the original picture instead
                if let Some(o) = wiki_original(u).filter(|_| c == 429 || c == 400 || c == 404) {
                    return fetch(&o, max);
                }
                return Err(format!("The picture service answered HTTP {c}."));
            }
            Err(e) => return Err(format!("Could not reach the picture service: {e}")),
        }
    };
    let mut buf = vec![];
    use std::io::Read;
    r.into_reader().take(max as u64 + 1).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    if buf.len() > max {
        return Err("That picture is larger than 30 MB.".into());
    }
    Ok(buf)
}

fn fetch_json(u: &str) -> Result<Value, String> {
    let d = fetch(u, 8 << 20)?;
    serde_json::from_slice(&d).map_err(|e| e.to_string())
}

fn screen() -> (u32, u32) {
    gdk::Display::default()
        .and_then(|d| d.monitors().item(0).and_downcast::<gdk::Monitor>())
        .map(|m| {
            let g = m.geometry();
            let s = m.scale_factor().max(1) as u32;
            (g.width() as u32 * s, g.height() as u32 * s)
        })
        .filter(|(w, h)| *w > 0 && *h > 0)
        .unwrap_or((1920, 1080))
}

fn pct(s: &str) -> String {
    s.bytes().map(|c| if c.is_ascii_alphanumeric() || b"-_.~".contains(&c) { (c as char).to_string() } else { format!("%{c:02X}") }).collect()
}

fn wiki_thumb(url: &str, w: u32) -> Option<String> {
    let rest = url.strip_prefix("https://upload.wikimedia.org/wikipedia/commons/")?;
    let (path, name) = rest.rsplit_once('/')?;
    let low = name.to_lowercase();
    let png = if low.ends_with(".svg") || low.ends_with(".tif") || low.ends_with(".tiff") { ".png" } else { "" };
    Some(format!("https://upload.wikimedia.org/wikipedia/commons/thumb/{path}/{name}/{w}px-{name}{png}"))
}

fn online_list(source: &str, pg: u32, category: &str, (w, h): (u32, u32)) -> Value {
    let r: Result<Value, String> = (|| {
        if source == "picsum" {
            let list = fetch_json(&format!("https://picsum.photos/v2/list?page={}&limit=18", pg + 1))?;
            let items: Vec<Value> = list.as_array().cloned().unwrap_or_default().iter().filter_map(|x| {
                let id = x["id"].as_str()?;
                id.chars().all(|c| c.is_ascii_digit()).then(|| json!({
                    "thumb": format!("https://picsum.photos/id/{id}/320/{}.jpg", (320 * h + w / 2) / w),
                    "full": format!("https://picsum.photos/id/{id}/{}/{}.jpg", w.min(3840), h.min(2160)),
                    "label": x["author"].as_str().unwrap_or("Picsum"),
                }))
            }).collect();
            return Ok(json!({"items": items, "more": true}));
        }
        if source == "wiki" {
            let term: String = category.chars().filter(|c| c.is_ascii_alphabetic() || *c == ' ').take(30).collect();
            let term = if term.is_empty() { "nature".to_string() } else { term };
            let q = pct(&format!("incategory:\"Featured pictures on Wikimedia Commons\" {term} filetype:bitmap"));
            let j = fetch_json(&format!("https://commons.wikimedia.org/w/api.php?action=query&format=json&generator=search&gsrnamespace=6&gsrlimit=18&gsroffset={}&gsrsearch={q}&prop=imageinfo&iiprop=url|size&iiurlwidth=330", pg * 18))?;
            let mut pages: Vec<Value> = j["query"]["pages"].as_object().map(|m| m.values().cloned().collect()).unwrap_or_default();
            pages.sort_by_key(|p| p["index"].as_i64().unwrap_or(0));
            let mut items = vec![];
            for p in &pages {
                let ii = &p["imageinfo"][0];
                let (iw, ih) = (ii["width"].as_f64().unwrap_or(0.0), ii["height"].as_f64().unwrap_or(0.0));
                if iw <= 0.0 || ih <= 0.0 || iw < w as f64 * 0.8 {
                    continue;
                }
                let need = (w as f64).max((h as f64 * iw / ih).ceil()).min(3840.0) as u32;
                let step = WIKI_STEPS.iter().copied().find(|s| *s >= need).unwrap_or(3840);
                let url = ii["url"].as_str().unwrap_or("");
                let full = if iw > step as f64 { wiki_thumb(url, step) } else { Some(url.to_string()) };
                if let (Some(full), Some(thumb)) = (full, ii["thumburl"].as_str()) {
                    let label: String = p["title"].as_str().unwrap_or("").trim_start_matches("File:").rsplit_once('.').map_or("", |x| x.0).chars().take(80).collect();
                    items.push(json!({"thumb": thumb, "full": full, "label": label}));
                }
            }
            return Ok(json!({"items": items, "more": pages.len() >= 18 && pg < 30}));
        }
        // Bing keeps the last 8 days per request; idx steps back through older ones
        let j = fetch_json(&format!("https://www.bing.com/HPImageArchive.aspx?format=js&idx={}&n=8&mkt=en-GB", pg * 8))?;
        let size = if w >= 2600 { "UHD" } else { "1920x1080" };
        let items: Vec<Value> = j["images"].as_array().cloned().unwrap_or_default().iter().filter_map(|x| {
            let base = x["urlbase"].as_str()?;
            let id = base.strip_prefix("/th?id=")?;
            id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)).then(|| {
                let label: String = x["title"].as_str().or(x["copyright"].as_str()).unwrap_or("Bing").chars().take(80).collect();
                json!({"thumb": format!("https://www.bing.com{base}_400x240.jpg"), "full": format!("https://www.bing.com{base}_{size}.jpg"), "label": label})
            })
        }).collect();
        Ok(json!({"items": items, "more": pg < 1}))
    })();
    r.unwrap_or_else(|e| json!({"error": if e.starts_with("Could not") { e } else { format!("Could not reach the picture service: {e}") }}))
}

/// Channels answered right away.
pub fn invoke(b: &B, ch: &str, a: &[Value]) -> Option<Value> {
    Some(match ch {
        "wallpaper:saved-list" => json!(saved(b).into_iter().map(|x| x.0).collect::<Vec<_>>()),
        "wallpaper:saved-use" => {
            let id = arg_str(a, 0);
            if !valid_id(&id) {
                return Some(json!({"error": "Unknown wallpaper."}));
            }
            match std::fs::read(dir(b).join(format!("{id}.img"))) {
                Ok(d) => use_picture(b, &d),
                Err(e) => json!({"error": e.to_string()}),
            }
        }
        "wallpaper:saved-remove" => {
            let id = arg_str(a, 0);
            json!(valid_id(&id) && std::fs::remove_file(dir(b).join(format!("{id}.img"))).is_ok())
        }
        _ => return None,
    })
}

/// Channels that go to the network or ask for a file: answered later. Returns true when handled.
pub fn async_invoke(b: &B, ch: &str, a: &[Value], src: &str, id: u64) -> bool {
    let src = src.to_string();
    match ch {
        "wallpaper:online-list" => {
            let (source, pg, cat) = (arg_str(a, 0), a.get(1).and_then(|v| v.as_u64()).unwrap_or(0).min(40) as u32, arg_str(a, 2));
            let scr = screen();
            sync::job(b, src, id, move || online_list(&source, pg, &cat, scr), |_, _| {});
        }
        "wallpaper:online-thumb" => {
            let u = arg_str(a, 0);
            sync::job(b, src, id, move || {
                if !allowed(&u) {
                    return json!("");
                }
                match fetch(&u, 8 << 20) {
                    Ok(d) => sniff(&d).map_or(json!(""), |m| json!(format!("data:{m};base64,{}", B64.encode(&d)))),
                    Err(_) => json!(""),
                }
            }, |_, _| {});
        }
        "wallpaper:online-set" => {
            let u = arg_str(a, 0);
            if !allowed(&u) {
                answer(b, &src, id, json!({"error": "That address is not an allowed picture source."}));
                return true;
            }
            let (tx, rx) = std::sync::mpsc::channel::<Result<Vec<u8>, String>>();
            std::thread::spawn(move || {
                let _ = tx.send(fetch(&u, 30 << 20).and_then(|d| if sniff(&d).is_some() { Ok(d) } else { Err("That was not a JPEG, PNG or WebP picture.".into()) }));
            });
            let b = b.clone();
            glib::timeout_add_local(Duration::from_millis(120), move || match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(_) => glib::ControlFlow::Break,
                Ok(r) => {
                    let v = match r {
                        Ok(d) => use_picture(&b, &d),
                        Err(e) => json!({"error": e}),
                    };
                    answer(&b, &src, id, v);
                    glib::ControlFlow::Break
                }
            });
        }
        "wallpaper:pick" => {
            let win = b.borrow().ui.win.clone();
            let d = gtk::FileDialog::new();
            d.set_title("Choose a wallpaper");
            let f = gtk::FileFilter::new();
            f.set_name(Some("Pictures"));
            for m in ["image/jpeg", "image/png", "image/webp"] {
                f.add_mime_type(m);
            }
            let fl = gio::ListStore::new::<gtk::FileFilter>();
            fl.append(&f);
            d.set_filters(Some(&fl));
            let b = b.clone();
            d.open(Some(&win), None::<&gio::Cancellable>, move |r| {
                let v = match r.ok().and_then(|f| f.path()) {
                    None => json!({"canceled": true}),
                    Some(p) => match std::fs::read(&p) {
                        Err(e) => json!({"error": e.to_string()}),
                        Ok(d) if d.len() > 30 << 20 => json!({"error": "That picture is larger than 30 MB."}),
                        Ok(d) if sniff(&d).is_none() => json!({"error": "That is not a JPEG, PNG or WebP picture."}),
                        Ok(d) => use_picture(&b, &d),
                    },
                };
                answer(&b, &src, id, v);
            });
        }
        _ => return false,
    }
    true
}

fn answer(b: &B, src: &str, id: u64, v: Value) {
    if let Some(view) = view_for(b, src) {
        view.run_js(&format!("window.__res({id},{v});"));
    }
}
