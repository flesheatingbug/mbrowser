//! The downloads button opens a list of recent downloads under it (as Edge does): open, show in folder,
//! cancel, remove; "See all downloads" opens my://downloads. It redraws while open, so progress moves.

use super::*;

fn fmt_b(n: i64) -> String {
    let n = n.max(0) as f64;
    if n < 1024.0 {
        format!("{n} B")
    } else if n < 1048576.0 {
        format!("{:.0} KB", n / 1024.0)
    } else if n < 1073741824.0 {
        format!("{:.1} MB", n / 1048576.0)
    } else {
        format!("{:.2} GB", n / 1073741824.0)
    }
}

fn link(text: &str) -> gtk::Button {
    let l = gtk::Button::with_label(text);
    l.add_css_class("flat");
    l.add_css_class("mb-dllink");
    l
}

fn act(b: &B, id: u64, what: &str) {
    invoke(b, "downloads:action", &[json!(id), json!(what)]);
}

fn fill(b: &B, list: &gtk::Box, pop: &gtk::Popover) {
    while let Some(c) = list.first_child() {
        list.remove(&c);
    }
    let items: Vec<Value> = b.borrow().downloads.iter().rev().take(30).cloned().collect();
    if items.is_empty() {
        let l = gtk::Label::new(Some("No downloads yet"));
        l.add_css_class("dim-label");
        l.set_margin_top(14);
        l.set_margin_bottom(14);
        list.append(&l);
    }
    for it in items {
        let id = it["id"].as_u64().unwrap_or(0);
        let name = it["name"].as_str().unwrap_or("download").to_string();
        let state = it["state"].as_str().unwrap_or("").to_string();
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.add_css_class("mb-dlrow");
        let ext = name.rsplit_once('.').map(|(_, e)| e.chars().take(4).collect::<String>().to_uppercase()).unwrap_or_default();
        let fi = gtk::Label::new(Some(&ext));
        fi.add_css_class("mb-dlfile");
        fi.set_valign(gtk::Align::Center);
        row.append(&fi);
        let col = gtk::Box::new(gtk::Orientation::Vertical, 2);
        col.set_hexpand(true);
        let n = gtk::Label::new(Some(&name));
        n.set_xalign(0.0);
        n.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        n.set_max_width_chars(34);
        n.set_tooltip_text(it["path"].as_str());
        col.append(&n);
        let st = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let (got, total) = (it["received"].as_i64().unwrap_or(0), it["total"].as_i64().unwrap_or(0));
        match state.as_str() {
            "completed" => {
                let o = link("Open file");
                let (b2, p2) = (b.clone(), pop.clone());
                o.connect_clicked(move |_| {
                    act(&b2, id, "open");
                    p2.popdown();
                });
                st.append(&o);
            }
            "progressing" => {
                let l = gtk::Label::new(Some(&format!("{}{} ·", fmt_b(got), if total > 0 { format!(" of {}", fmt_b(total)) } else { String::new() })));
                l.add_css_class("dim-label");
                st.append(&l);
                let c = link("Cancel");
                let b2 = b.clone();
                c.connect_clicked(move |_| act(&b2, id, "cancel"));
                st.append(&c);
            }
            _ => {
                let t = it["error"].as_str().map(String::from).unwrap_or_else(|| if state == "cancelled" { "Cancelled".into() } else { state.clone() });
                let l = gtk::Label::new(Some(&t));
                l.add_css_class("dim-label");
                st.append(&l);
            }
        }
        col.append(&st);
        if state == "progressing" && total > 0 {
            let bar = gtk::ProgressBar::new();
            bar.set_fraction((got as f64 / total as f64).clamp(0.0, 1.0));
            col.append(&bar);
        }
        row.append(&col);
        if state == "completed" {
            let sh = icons::button("folder-down", "Show in folder");
            let (b2, p2) = (b.clone(), pop.clone());
            sh.connect_clicked(move |_| {
                act(&b2, id, "show");
                p2.popdown();
            });
            sh.set_valign(gtk::Align::Center);
            row.append(&sh);
        }
        if state != "progressing" {
            let rm = icons::button("x", "Remove from list");
            let b2 = b.clone();
            rm.connect_clicked(move |_| act(&b2, id, "remove"));
            rm.set_valign(gtk::Align::Center);
            row.append(&rm);
        }
        row_menu(b, list, pop, &row, id, &state, it["url"].as_str().is_some_and(|u| !u.is_empty()));
        list.append(&row);
    }
}

/// Right-click on a row: the same actions as the buttons plus "Add to zip archive". The menu hangs off the
/// list (rows are rebuilt while downloads move, which would take a menu parented to a row with them).
fn row_menu(b: &B, list: &gtk::Box, pop: &gtk::Popover, row: &gtk::Box, id: u64, state: &str, has_url: bool) {
    let g = gtk::GestureClick::new();
    g.set_button(3);
    let (b, list, pop, r, state) = (b.clone(), list.clone(), pop.clone(), row.clone(), state.to_string());
    g.connect_pressed(move |g, _, x, y| {
        g.set_state(gtk::EventSequenceState::Claimed);
        let at = r.compute_point(&list, &gtk::graphene::Point::new(x as f32, y as f32)).map(|p| (p.x() as f64, p.y() as f64));
        let mut items: Vec<Item> = vec![];
        let a = |what: &'static str, close: bool| {
            let (b, pop) = (b.clone(), pop.clone());
            move || {
                act(&b, id, what);
                if close {
                    pop.popdown();
                }
            }
        };
        if state == "completed" {
            items.push(item("Open file", a("open", true)));
            items.push(item("Show in folder", a("show", true)));
            items.push(item("Add to zip archive", a("zip", false)));
            items.push(item("-", || {}));
        }
        if state == "progressing" {
            items.push(item("Cancel", a("cancel", false)));
        }
        if has_url {
            items.push(item("Copy download link", a("copyUrl", false)));
        }
        items.push(item("Copy file path", a("copyPath", false)));
        if state != "progressing" {
            items.push(item("-", || {}));
            items.push(item("Remove from list", a("remove", false)));
        }
        popup_menu(&list, at, items);
    });
    row.add_controller(g);
}

pub fn open(b: &B, btn: &gtk::Button) {
    let pop = gtk::Popover::new();
    pop.set_has_arrow(false);
    pop.add_css_class("mb-dlpanel");
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    col.set_size_request(380, -1);

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    head.set_margin_start(10);
    head.set_margin_end(4);
    head.set_margin_top(4);
    head.set_margin_bottom(6);
    let t = gtk::Label::new(Some("Downloads"));
    t.add_css_class("heading");
    t.set_xalign(0.0);
    t.set_hexpand(true);
    head.append(&t);
    let fb = icons::button("folder", "Open downloads folder");
    {
        let pop = pop.clone();
        fb.connect_clicked(move |_| {
            let _ = crate::log::cmd("xdg-open").arg(downloads_dir()).spawn();
            pop.popdown();
        });
    }
    head.append(&fb);
    let cb = icons::button("x", "Close");
    {
        let pop = pop.clone();
        cb.connect_clicked(move |_| pop.popdown());
    }
    head.append(&cb);
    col.append(&head);

    let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(440);
    scroll.set_child(Some(&list));
    col.append(&scroll);

    col.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let all = link("See all downloads");
    all.set_halign(gtk::Align::Start);
    all.set_hexpand(true);
    {
        let (b, pop) = (b.clone(), pop.clone());
        all.connect_clicked(move |_| {
            pop.popdown();
            open_page(&b, "my://downloads");
        });
    }
    let foot = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    foot.set_margin_top(4);
    foot.append(&all);
    let clear = link("Clear finished");
    clear.set_tooltip_text(Some("Remove finished, failed and cancelled downloads from the list"));
    {
        let (b, list, pop) = (b.clone(), list.clone(), pop.clone());
        clear.connect_clicked(move |_| {
            act(&b, 0, "removeAll");
            fill(&b, &list, &pop);
        });
    }
    foot.append(&clear);
    col.append(&foot);

    pop.set_child(Some(&col));
    pop.set_parent(btn);
    fill(b, &list, &pop);
    // redraw while open (progress), but only when the list changed
    {
        let (b, list, pop2) = (b.clone(), list.clone(), pop.clone());
        let last = RefCell::new(String::new());
        glib::timeout_add_local(Duration::from_millis(500), move || {
            if !pop2.is_visible() {
                return glib::ControlFlow::Break;
            }
            let now = serde_json::to_string(&b.borrow().downloads).unwrap_or_default();
            if *last.borrow() != now {
                *last.borrow_mut() = now;
                fill(&b, &list, &pop2);
            }
            glib::ControlFlow::Continue
        });
    }
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    pop.popup();
}
