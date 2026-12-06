//! The icon at the left of the address bar: click for what is known about the site (connection, certificate,
//! zoom, identity, stored data); drag it to the desktop or a folder to make a shortcut to the page.

use super::*;
use gio::prelude::*;

/// Wire the site icon of one window.
pub fn attach(b: &B, wid: u32, sec: &gtk::DrawingArea) {
    {
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        let (b, s) = (b.clone(), sec.clone());
        click.connect_released(move |g, n, _, _| {
            if n == 1 && g.current_button() == gdk::BUTTON_PRIMARY {
                set_cur(&b, wid);
                open(&b, &s);
            }
        });
        sec.add_controller(click);
    }
    // drag the icon out: a link file (desktop / file manager) plus the address as text
    let drag = gtk::DragSource::new();
    drag.set_actions(gdk::DragAction::COPY);
    {
        let b = b.clone();
        drag.connect_prepare(move |_, _, _| {
            set_cur(&b, wid);
            let (url, title) = page(&b)?;
            if !is_web(&url) {
                return None;
            }
            let file = link_file(&url, &title)?;
            let files = gdk::FileList::from_array(&[gio::File::for_path(&file)]);
            let text = gdk::ContentProvider::for_value(&url.to_value());
            Some(gdk::ContentProvider::new_union(&[gdk::ContentProvider::for_value(&files.to_value()), text]))
        });
    }
    {
        let s = sec.clone();
        drag.connect_drag_begin(move |d, _| {
            let p = gtk::WidgetPaintable::new(Some(&s));
            d.set_icon(Some(&p), 8, 8);
        });
    }
    sec.add_controller(drag);
}

fn page(b: &B) -> Option<(String, String)> {
    let br = b.borrow();
    br.tabs.iter().find(|t| t.id == br.active).map(|t| (t.url.clone(), t.title.clone()))
}

/// A freedesktop link file named after the page, in a temporary folder.
fn link_file(url: &str, title: &str) -> Option<PathBuf> {
    let base = std::env::var("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir()).join("mbrowser-links");
    let _ = std::fs::create_dir_all(&base);
    let host = host_of(url);
    let name: String = if title.trim().is_empty() { host.clone() } else { title.trim().to_string() };
    let safe: String = name.chars().map(|c| if c == '/' || c == '\\' || c.is_control() { '-' } else { c }).take(80).collect();
    let f = base.join(format!("{}.desktop", safe.trim()));
    let esc = |s: &str| s.replace('\n', " ");
    let text = format!("[Desktop Entry]\nVersion=1.0\nType=Link\nName={}\nURL={}\nIcon=text-html\n", esc(&name), esc(url));
    std::fs::write(&f, text).ok()?;
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755));
    Some(f)
}

fn row(text: &str, dim: bool) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_wrap(true);
    l.set_max_width_chars(46);
    if dim {
        l.add_css_class("dim-label");
    }
    l
}

fn cn(dn: &str) -> String {
    dn.split(',').find_map(|p| p.trim().strip_prefix("CN=")).map(String::from).unwrap_or_else(|| dn.to_string())
}

fn open(b: &B, sec: &gtk::DrawingArea) {
    let Some((url, _)) = page(b) else { return };
    let view = active_view(b);
    let pop = gtk::Popover::new();
    pop.add_css_class("mb-siteinfo");
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 8);
    for m in [bx.set_margin_top(10), bx.set_margin_bottom(10), bx.set_margin_start(12), bx.set_margin_end(12)] {
        let _ = m;
    }
    let host = host_of(&url);
    if !is_web(&url) {
        let h = row(if url.starts_with("my://") { "mbrowser page" } else { "Search or type a web address" }, false);
        h.add_css_class("heading");
        bx.append(&h);
        if url.starts_with("my://") {
            bx.append(&row("This page is part of the browser.", true));
        }
    } else {
        let h = row(&host, false);
        h.add_css_class("heading");
        bx.append(&h);
        let tls = view.as_ref().and_then(|v| v.tls_info());
        if url.starts_with("https://") {
            match &tls {
                Some((_, flags)) if !flags.is_empty() => {
                    let l = row("⚠ The certificate of this site has problems. Do not enter passwords or payment details here.", false);
                    l.add_css_class("error");
                    bx.append(&l);
                }
                _ => {
                    let l = row("🔒 Connection is secure", false);
                    l.add_css_class("mb-secure");
                    bx.append(&l);
                    bx.append(&row("What you send and receive is encrypted on the way.", true));
                }
            }
            if let Some((cert, _)) = &tls {
                let subj = cert.subject_name().map(|s| cn(&s)).unwrap_or_default();
                let iss = cert.issuer_name().map(|s| cn(&s)).unwrap_or_default();
                let until = cert.not_valid_after().and_then(|d| d.to_local().ok()).and_then(|d| d.format("%e %B %Y").ok()).map(|s| s.trim().to_string()).unwrap_or_default();
                let mut t = String::new();
                if !subj.is_empty() {
                    t.push_str(&format!("Certificate for {subj}"));
                }
                if !iss.is_empty() {
                    t.push_str(&format!("{}issued by {iss}", if t.is_empty() { "Issued by " } else { ", " }).replace("Issued by issued by", "Issued by"));
                }
                if !until.is_empty() {
                    t.push_str(&format!("{}valid until {until}", if t.is_empty() { "Valid until " } else { ", " }).replace("Valid until valid until", "Valid until"));
                }
                if !t.is_empty() {
                    bx.append(&row(&format!("{t}."), true));
                }
            }
        } else {
            let l = row("⚠ Not secure", false);
            l.add_css_class("error");
            bx.append(&l);
            bx.append(&row("This page does not use HTTPS, so others on the network could read or change what you send.", true));
        }
        bx.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        // zoom of this site
        if let Some(v) = &view {
            let pct = (v.zoom_level() * 100.0).round() as i64;
            let r = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let l = row(&format!("Zoom: {pct}%"), false);
            l.set_hexpand(true);
            r.append(&l);
            if pct != 100 {
                let reset = gtk::Button::with_label("Reset");
                let (b, p) = (b.clone(), pop.clone());
                reset.connect_clicked(move |_| {
                    zoom(&b, 0);
                    p.popdown();
                });
                r.append(&reset);
            }
            bx.append(&r);
        }
        // identity (user agent) used for this site
        {
            let r = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let who = ctxmenu::identity_for(b, &url).unwrap_or_else(|| "Automatic".into());
            let l = row(&format!("Identifies as: {who}"), false);
            l.set_hexpand(true);
            r.append(&l);
            let chg = gtk::Button::with_label("Change…");
            let (b, p, s) = (b.clone(), pop.clone(), sec.clone());
            chg.connect_clicked(move |_| {
                p.popdown();
                ctxmenu::identity_menu(&b, s.upcast_ref());
            });
            r.append(&chg);
            bx.append(&r);
        }
        // cookies and other data this site stored
        {
            let r = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let l = row("Cookies and site data", false);
            l.set_hexpand(true);
            r.append(&l);
            let clear = gtk::Button::with_label("Clear");
            let (b, l2, h) = (b.clone(), l.clone(), host.clone());
            clear.connect_clicked(move |btn| {
                btn.set_sensitive(false);
                clear_site(&b, &h, l2.clone());
            });
            r.append(&clear);
            bx.append(&r);
        }
        bx.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        bx.append(&row("Tip: drag this icon to your desktop or a folder to make a shortcut to this page.", true));
    }
    pop.set_child(Some(&bx));
    pop.set_parent(sec);
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    pop.popup();
}

/// Remove everything this site (and its subdomains) stored, then reload its open tabs.
fn clear_site(b: &B, host: &str, label: gtk::Label) {
    let ns = b.borrow().ns.clone();
    let Some(m) = ns.website_data_manager() else { return };
    let base = host.split(':').next().unwrap_or("").trim_start_matches("www.").to_string();
    let m2 = m.clone();
    let b = b.clone();
    m.fetch(webkit6::WebsiteDataTypes::ALL, None::<&gio::Cancellable>, move |r| {
        let Ok(list) = r else { return };
        let mine: Vec<webkit6::WebsiteData> = list.into_iter().filter(|d| d.name().is_some_and(|n| n == base || n.ends_with(&format!(".{base}")) || base.ends_with(&format!(".{n}")))).collect();
        let n = mine.len();
        // the callback must be Send; it runs on this (the main) thread, so the guard is only for the type system
        let g = glib::thread_guard::ThreadGuard::new((b.clone(), label.clone(), base.clone()));
        m2.remove(webkit6::WebsiteDataTypes::ALL, &mine.iter().collect::<Vec<_>>(), None::<&gio::Cancellable>, move |_| {
            let (b, label, base) = g.get_ref();
            label.set_text(if n == 0 { "Nothing stored for this site" } else { "Cleared. The page reloads." });
            let views: Vec<WebView> = b.borrow().tabs.iter().filter(|t| host_of(&t.url).trim_start_matches("www.").ends_with(base.as_str())).map(|t| t.view.clone()).collect();
            for v in views {
                v.reload();
            }
        });
    });
}
