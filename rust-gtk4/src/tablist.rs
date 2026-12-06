//! All Tabs / Recently closed: a searchable list of every window's tabs, tabs open on other synced
//! devices, and recently closed tabs (kept across restarts in closed.json). Sections fold away; the
//! choice is remembered (tablist.json).

use super::*;

struct Row {
    title: String,
    url: String,
    fav: Option<gdk::Texture>,
    note: String,
    active: bool,
    pinned: bool,
}

fn matches_q(q: &[String], r: &Row) -> bool {
    let s = format!("{} {}", r.title, r.url).to_lowercase();
    q.iter().all(|w| s.contains(w.as_str()))
}

pub fn open(b: &B, btn: &gtk::Button) {
    let pop = gtk::Popover::new();
    pop.set_has_arrow(false);
    pop.add_css_class("mb-tl");
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search open, other-device and recently closed tabs…"));
    search.set_margin_start(6);
    search.set_margin_end(6);
    search.set_margin_top(6);
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(560);
    scroll.set_min_content_width(460);
    scroll.set_child(Some(&list));
    let col = gtk::Box::new(gtk::Orientation::Vertical, 6);
    col.append(&search);
    col.append(&scroll);
    pop.set_child(Some(&col));
    pop.set_parent(btn);
    pop.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });

    let render: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let r = {
        let b = b.clone();
        let list = list.clone();
        let search = search.clone();
        let pop = pop.clone();
        let render = render.clone();
        Rc::new(move || {
            let again = render.borrow().clone();
            fill(&b, &list, &search.text(), &pop, again);
        }) as Rc<dyn Fn()>
    };
    *render.borrow_mut() = Some(r.clone());
    {
        let r = r.clone();
        search.connect_search_changed(move |_| r());
    }
    {
        let pop = pop.clone();
        search.connect_stop_search(move |_| pop.popdown());
    }
    {
        // Enter opens the first entry
        let list = list.clone();
        search.connect_activate(move |_| {
            if let Some(btn) = first_button(&list) {
                btn.emit_clicked();
            }
        });
    }
    r();
    pop.popup();
    search.grab_focus();
}

fn first_button(w: &gtk::Box) -> Option<gtk::Button> {
    let mut c = w.first_child();
    while let Some(x) = c {
        if x.has_css_class("mb-tl-row") {
            return x.first_child().and_then(|f| f.downcast::<gtk::Button>().ok());
        }
        c = x.next_sibling();
    }
    None
}

fn fill(b: &B, list: &gtk::Box, text: &str, pop: &gtk::Popover, again: Option<Rc<dyn Fn()>>) {
    while let Some(c) = list.first_child() {
        list.remove(&c);
    }
    let q: Vec<String> = text.to_lowercase().split_whitespace().map(|s| s.to_string()).collect();
    let searching = !q.is_empty();
    let again = again.unwrap_or_else(|| Rc::new(|| {}));

    // what to show
    let (wins, others, closed, fold) = {
        let br = b.borrow();
        let many = br.wins.len() > 1;
        let wins: Vec<(u32, String, Vec<(u32, Row)>)> = br
            .wins
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let tabs = br
                    .tabs
                    .iter()
                    .filter(|t| t.win == w.id)
                    .map(|t| {
                        let title = t.custom.clone().unwrap_or_else(|| if t.title.is_empty() { t.pending.clone().unwrap_or_else(|| t.url.clone()) } else { t.title.clone() });
                        let note = if t.private { "Private".to_string() } else { String::new() };
                        (t.id, Row { title, url: t.pending.clone().unwrap_or_else(|| t.url.clone()), fav: if is_web(&t.url) { t.view.favicon() } else { None }, note, active: br.cur == w.id && t.id == w.active, pinned: t.pinned })
                    })
                    .collect();
                (w.id, if many { format!("Window {}{}", i + 1, if w.private { " (private)" } else { "" }) } else { String::new() }, tabs)
            })
            .collect();
        let others: Vec<(String, Vec<Row>)> = br
            .x
            .remote_tabs
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|d| {
                        let tabs = d["tabs"]
                            .as_array()
                            .map(|t| {
                                t.iter()
                                    .filter_map(|t| {
                                        let url = t["url"].as_str()?.to_string();
                                        is_web(&url).then(|| Row { title: t["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(&url).to_string(), url, fav: None, note: String::new(), active: false, pinned: false })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        (d["device"].as_str().unwrap_or("Other device").to_string(), tabs)
                    })
                    .filter(|(_, t): &(String, Vec<Row>)| !t.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let closed: Vec<(usize, Row)> = br
            .closed
            .iter()
            .enumerate()
            .rev()
            .take(25)
            .map(|(i, c)| {
                let url = c["url"].as_str().unwrap_or("").to_string();
                (i, Row { title: c["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(&url).to_string(), url, fav: None, note: String::new(), active: false, pinned: false })
            })
            .collect();
        (wins, others, closed, br.x.tl_fold.clone())
    };

    let header = |key: &str, text: &str, n: usize, sub: bool| -> bool {
        let off = fold.contains(key) && !searching;
        let h = gtk::Button::with_label(&format!("{} {} ({n})", if off { "▸" } else { "▾" }, text));
        h.add_css_class("flat");
        h.add_css_class("mb-tl-head");
        if sub {
            h.add_css_class("mb-tl-sub");
        }
        if let Some(l) = h.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
            l.set_xalign(0.0);
        }
        let b = b.clone();
        let key = key.to_string();
        let again = again.clone();
        h.connect_clicked(move |_| {
            {
                let mut br = b.borrow_mut();
                if !br.x.tl_fold.remove(&key) {
                    br.x.tl_fold.insert(key.clone());
                }
            }
            schedule_save(&b);
            again();
        });
        list.append(&h);
        off
    };
    let empty = |text: &str| {
        let l = gtk::Label::new(Some(text));
        l.add_css_class("mb-dim");
        l.set_xalign(0.0);
        l.set_margin_start(12);
        l.set_margin_top(4);
        l.set_margin_bottom(4);
        list.append(&l);
    };

    // open tabs
    let total: usize = wins.iter().map(|(_, _, t)| t.iter().filter(|(_, r)| matches_q(&q, r)).count()).sum();
    if !header("open", "Open tabs", total, false) {
        for (wid, name, tabs) in &wins {
            let shown: Vec<&(u32, Row)> = tabs.iter().filter(|(_, r)| matches_q(&q, r)).collect();
            if shown.is_empty() {
                continue;
            }
            if !name.is_empty() && header(&format!("win{wid}"), name, shown.len(), true) {
                continue;
            }
            for (tid, r) in shown {
                let tid = *tid;
                let (b1, b2, p1, again) = (b.clone(), b.clone(), pop.clone(), again.clone());
                add_row(list, r, None, move || {
                    p1.popdown();
                    if let Some(ui) = tab_ui(&b1, tid) {
                        ui.win.present();
                    }
                    if let Some(w) = tab_win(&b1.borrow(), tid) {
                        set_cur(&b1, w);
                    }
                    switch_tab(&b1, tid);
                }, Some(Box::new(move || {
                    close_tab(&b2, tid);
                    let again = again.clone();
                    glib::idle_add_local_once(move || again());
                })));
            }
        }
        if total == 0 {
            empty("No matching tabs");
        }
    }
    // other devices
    for (dev, tabs) in &others {
        let shown: Vec<&Row> = tabs.iter().filter(|r| matches_q(&q, r)).collect();
        if searching && shown.is_empty() {
            continue;
        }
        if header(&format!("dev-{dev}"), &format!("{dev} (other device)"), shown.len(), false) {
            continue;
        }
        for r in shown {
            let (b1, p1, u) = (b.clone(), pop.clone(), r.url.clone());
            add_row(list, r, Some("Open"), move || {
                p1.popdown();
                new_tab(&b1, Some(&u), false, false);
            }, None);
        }
    }
    // recently closed
    let shown: Vec<&(usize, Row)> = closed.iter().filter(|(_, r)| matches_q(&q, r)).collect();
    if !header("closed", "Recently closed", shown.len(), false) {
        for (idx, r) in &shown {
            let (b1, p1, idx) = (b.clone(), pop.clone(), *idx);
            add_row(list, r, Some("Reopen"), move || {
                p1.popdown();
                reopen_closed_at(&b1, idx);
            }, None);
        }
        if shown.is_empty() {
            empty(if searching { "No matches" } else { "Nothing closed recently" });
        }
    }
}

fn add_row(list: &gtk::Box, r: &Row, note: Option<&str>, on_click: impl Fn() + 'static, on_close: Option<Box<dyn Fn()>>) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    row.add_css_class("mb-tl-row");
    if r.active {
        row.add_css_class("mb-on");
    }
    let inner = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    match &r.fav {
        Some(t) => {
            let img = gtk::Image::from_paintable(Some(t));
            img.set_pixel_size(16);
            inner.append(&img);
        }
        None => inner.append(&icons::icon("globe", 16)),
    }
    let text = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text.set_hexpand(true);
    let t = gtk::Label::new(Some(&format!("{}{}", if r.pinned { "📌 " } else { "" }, r.title)));
    t.set_xalign(0.0);
    t.set_ellipsize(pango::EllipsizeMode::End);
    t.set_max_width_chars(50);
    let u = gtk::Label::new(Some(&r.url));
    u.set_xalign(0.0);
    u.add_css_class("mb-dim");
    u.set_ellipsize(pango::EllipsizeMode::Middle);
    u.set_max_width_chars(60);
    text.append(&t);
    text.append(&u);
    inner.append(&text);
    for n in [Some(r.note.as_str()).filter(|s| !s.is_empty()), note].into_iter().flatten() {
        let l = gtk::Label::new(Some(n));
        l.add_css_class("mb-tl-win");
        inner.append(&l);
    }
    let main = gtk::Button::new();
    main.set_child(Some(&inner));
    main.add_css_class("flat");
    main.set_hexpand(true);
    main.set_tooltip_text(Some(&r.url));
    main.connect_clicked(move |_| on_click());
    row.append(&main);
    if let Some(f) = on_close {
        let x = icons::button("x", "Close tab");
        x.add_css_class("mb-x");
        x.connect_clicked(move |_| f());
        row.append(&x);
    }
    list.append(&row);
}
