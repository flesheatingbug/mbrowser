//! Opt-in mouse gestures (`pages.mouseGestures`): hold the right button and draw.
//! ← back, → forward, ↓ new tab, ↓→ close tab, ↑↓ reload, ↑ scroll to top.
//!
//! WebKit opens its context menu as soon as the right button goes down, so with gestures on the press is
//! kept from the page. A right click without movement then opens our own context menu (links, images,
//! navigation). Over text fields and selected text the page keeps its own menu and no gesture starts.

use super::*;

/// The tab whose page is at (x, y) of the content overlay (a split view has several).
fn tab_at(b: &B, ui: &Ui, x: f64, y: f64) -> Option<u32> {
    let mut w = ui.over.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(cur) = w {
        if let Some(v) = cur.downcast_ref::<WebView>() {
            return b.borrow().tabs.iter().find(|t| &t.view == v).map(|t| t.id);
        }
        w = cur.parent();
    }
    None
}

pub fn wire(b: &B, wid: u32, ui: &Rc<Ui>) {
    let g = gtk::GestureDrag::new();
    g.set_button(3);
    g.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let b = b.clone();
        let ui = ui.clone();
        g.connect_drag_begin(move |g, x, y| {
            let on = s_bool(&b.borrow().settings, "pages.mouseGestures", false);
            let tid = if on { tab_at(&b, &ui, x, y) } else { None };
            let page_menu = tid.map_or(true, |t| b.borrow().tabs.iter().find(|x| x.id == t).map_or(true, |x| x.hit_edit));
            if page_menu {
                g.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            g.set_state(gtk::EventSequenceState::Claimed);
            b.borrow_mut().gest = Some((tid.unwrap_or(0), x, y, x, y, String::new()));
        });
    }
    {
        let b = b.clone();
        g.connect_drag_update(move |g, dx, dy| {
            let Some((sx, sy)) = g.start_point() else { return };
            let (x, y) = (sx + dx, sy + dy);
            let changed = {
                let mut br = b.borrow_mut();
                let Some(st) = br.gest.as_mut() else { return };
                let (mx, my) = (x - st.3, y - st.4);
                if mx.hypot(my) < 24.0 {
                    return;
                }
                let d = if mx.abs() > my.abs() { if mx > 0.0 { 'R' } else { 'L' } } else if my > 0.0 { 'D' } else { 'U' };
                st.3 = x;
                st.4 = y;
                if st.5.ends_with(d) {
                    false
                } else {
                    st.5.push(d);
                    true
                }
            };
            if changed {
                push(&b);
            }
        });
    }
    {
        let b = b.clone();
        let ui = ui.clone();
        g.connect_drag_end(move |_, _, _| {
            let Some((tid, x, y, _, _, dirs)) = b.borrow_mut().gest.take() else { return };
            push(&b);
            let b = b.clone();
            let ui = ui.clone();
            glib::idle_add_local_once(move || {
                set_cur(&b, wid);
                if tab_win(&b.borrow(), tid).is_some() && b.borrow().active != tid {
                    switch_tab(&b, tid);
                }
                if dirs.is_empty() {
                    context_menu(&b, &ui, tid, x, y);
                } else {
                    run(&b, tid, &dirs);
                }
            });
        });
    }
    ui.over.add_controller(g);
}

fn run(b: &B, tid: u32, dirs: &str) {
    let Some((v, private)) = b.borrow().tabs.iter().find(|t| t.id == tid).map(|t| (t.view.clone(), t.private)) else { return };
    match dirs {
        "L" => go_back(b),
        "R" => {
            if v.can_go_forward() {
                v.go_forward();
            }
        }
        "D" => {
            new_tab(b, None, private, false);
        }
        "DR" => close_tab(b, tid),
        "UD" => v.reload(),
        "U" => v.run_js("window.scrollTo({top:0,behavior:'smooth'})"),
        _ => {}
    }
}

/// The right-click menu when gestures hold back WebKit's own.
fn context_menu(b: &B, ui: &Ui, tid: u32, x: f64, y: f64) {
    let Some((v, link, img, private)) = b.borrow().tabs.iter().find(|t| t.id == tid).map(|t| (t.view.clone(), t.hover.clone(), t.hit_img.clone(), t.private)) else { return };
    let clip = ui.win.clipboard();
    let c = || b.clone();
    let mut items: Vec<Item> = vec![];
    if !link.is_empty() {
        { let b = c(); let u = link.clone(); items.push(item("Open link in new tab", move || { open_tab(&b, NewTab { url: Some(&u), private, background: true, opener: Some(tid), ..Default::default() }); })); }
        { let b = c(); let u = link.clone(); items.push(item("Open link in new window", move || { let w = new_window(&b, false); open_tab(&b, NewTab { url: Some(&u), win: Some(w), ..Default::default() }); })); }
        { let b = c(); let u = link.clone(); items.push(item("Open link in private window", move || { let w = new_window(&b, true); open_tab(&b, NewTab { url: Some(&u), win: Some(w), private: true, ..Default::default() }); })); }
        { let cl = clip.clone(); let u = link.clone(); items.push(item("Copy link address", move || cl.set_text(&u))); }
        items.push(item("-", || {}));
    }
    if !img.is_empty() {
        { let b = c(); let u = img.clone(); items.push(item("Open image in new tab", move || { open_tab(&b, NewTab { url: Some(&u), private, background: true, opener: Some(tid), ..Default::default() }); })); }
        { let cl = clip.clone(); let u = img.clone(); items.push(item("Copy image address", move || cl.set_text(&u))); }
        items.push(item("-", || {}));
    }
    { let b = c(); items.push(item("Back", move || go_back(&b))); }
    { let v = v.clone(); items.push(item("Forward", move || { if v.can_go_forward() { v.go_forward(); } })); }
    { let v = v.clone(); items.push(item("Reload", move || v.reload())); }
    items.push(item("-", || {}));
    { let v = v.clone(); items.push(item("Select all", move || v.execute_editing_command("SelectAll"))); }
    { let cl = clip.clone(); let u = v.uri().map(|s| s.to_string()).unwrap_or_default(); items.push(item("Copy page address", move || cl.set_text(&u))); }
    { let b = c(); items.push(item("View page source", move || view_source(&b))); }
    { let b = c(); items.push(item("Inspect", move || dev_tools(&b))); }
    popup_menu(&ui.over, Some((x, y)), items);
}
