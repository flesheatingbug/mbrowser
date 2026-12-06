//! Split view: several tabs of one window side by side, with draggable dividers.
//!
//! `Win.split` lists the tabs, left to right. Their pages leave the window's `Stack` and sit in columns
//! (`gtk::Box`, class `mb-col`) inside nested `gtk::Paned`s, which together are the stack page "split".
//! Any change rebuilds that page from `Win.split`.

use super::*;

fn win_split(br: &Br, wid: u32) -> Vec<u32> {
    br.wins.iter().find(|w| w.id == wid).map(|w| w.split.clone()).unwrap_or_default()
}

/// Lay the window's split out again from `Win.split` (fewer than two tabs closes it).
pub fn rebuild(b: &B, wid: u32) {
    let Some((ui, old_cols, old_root, ids)) = ({
        let mut br = b.borrow_mut();
        let alive: Vec<u32> = br.tabs.iter().filter(|t| t.win == wid).map(|t| t.id).collect();
        br.wins.iter_mut().find(|w| w.id == wid).map(|w| {
            w.split.retain(|t| alive.contains(t));
            w.split.dedup();
            if w.split.len() < 2 {
                w.split.clear();
            }
            (w.ui.clone(), std::mem::take(&mut w.split_cols), w.split_root.take(), w.split.clone())
        })
    }) else {
        return;
    };
    // every page back into the stack first
    for (tid, col) in &old_cols {
        if let Some(v) = tab_view(b, *tid) {
            if v.parent().as_ref() == Some(col.upcast_ref::<gtk::Widget>()) {
                col.remove(&v);
                ui.stack.add_named(&v, Some(&tid.to_string()));
            }
        }
    }
    if let Some(r) = old_root {
        ui.stack.remove(&r);
    }
    if ids.len() >= 2 {
        let mut cols: Vec<(u32, gtk::Box)> = vec![];
        for &tid in &ids {
            let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
            col.add_css_class("mb-col");
            col.set_hexpand(true);
            col.set_size_request(160, -1);
            let pending = b.borrow_mut().tabs.iter_mut().find(|t| t.id == tid).and_then(|t| t.pending.take());
            if let Some(v) = tab_view(b, tid) {
                if v.parent().is_some() {
                    ui.stack.remove(&v);
                }
                col.append(&v);
                if let Some(u) = pending {
                    v.load_uri(&u);
                }
            }
            // clicking into a column makes its tab the active one
            let click = gtk::GestureClick::new();
            click.set_button(0);
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            {
                let b = b.clone();
                click.connect_pressed(move |_, _, _, _| {
                    if b.borrow().wins.iter().any(|w| w.id == wid && w.active != tid) {
                        let b = b.clone();
                        glib::idle_add_local_once(move || switch_tab(&b, tid));
                    }
                });
            }
            col.add_controller(click);
            cols.push((tid, col));
        }
        let mut root: gtk::Widget = cols.last().unwrap().1.clone().upcast();
        let mut paneds = vec![];
        for (_, col) in cols.iter().rev().skip(1) {
            let p = gtk::Paned::new(gtk::Orientation::Horizontal);
            p.set_wide_handle(true);
            p.set_start_child(Some(col));
            p.set_end_child(Some(&root));
            p.set_shrink_start_child(false);
            p.set_shrink_end_child(false);
            root = p.clone().upcast();
            paneds.push(p);
        }
        paneds.reverse();
        ui.stack.add_named(&root, Some("split"));
        // equal columns to start with
        let n = ids.len() as i32;
        let stack = ui.stack.clone();
        glib::idle_add_local_once(move || {
            let mut left = stack.width().max(n * 160);
            for (i, p) in paneds.iter().enumerate() {
                let pos = left / (n - i as i32);
                p.set_position(pos);
                left -= pos + 6;
            }
        });
        if let Some(w) = b.borrow_mut().wins.iter_mut().find(|w| w.id == wid) {
            w.split_root = Some(root);
            w.split_cols = cols;
        }
    }
    let active = b.borrow().wins.iter().find(|w| w.id == wid).map(|w| w.active).unwrap_or(0);
    show(b, wid, active);
    push(b);
    schedule_save(b);
}

/// Show tab `tid` in its window: the split page when it is part of the split.
pub fn show(b: &B, wid: u32, tid: u32) {
    let Some((ui, cols, in_split)) = ({
        let br = b.borrow();
        br.wins.iter().find(|w| w.id == wid).map(|w| (w.ui.clone(), w.split_cols.clone(), w.split.contains(&tid) && w.split_root.is_some()))
    }) else {
        return;
    };
    for (t, col) in &cols {
        if *t == tid {
            col.add_css_class("mb-col-active");
        } else {
            col.remove_css_class("mb-col-active");
        }
    }
    if in_split {
        ui.stack.set_visible_child_name("split");
    } else {
        ui.stack.set_visible_child_name(&tid.to_string());
    }
}

/// Put tab `tid` into its window's split view (starting one with the active tab when there is none).
pub fn add(b: &B, wid: u32, tid: u32, left: bool) {
    {
        let mut br = b.borrow_mut();
        let neighbour = {
            let mine: Vec<u32> = br.tabs.iter().filter(|t| t.win == wid).map(|t| t.id).collect();
            let i = mine.iter().position(|x| *x == tid).unwrap_or(0);
            mine.get(i + 1).or(if i > 0 { mine.get(i - 1) } else { None }).copied()
        };
        let Some(w) = br.wins.iter_mut().find(|w| w.id == wid) else { return };
        if w.split.contains(&tid) {
            return;
        }
        if w.split.is_empty() {
            // the tab you are on plus this one; dragging the active tab itself pairs it with a neighbour
            let other = if w.active != tid { Some(w.active) } else { neighbour };
            let Some(o) = other else { return };
            w.split.push(o);
        }
        if left {
            w.split.insert(0, tid);
        } else {
            w.split.push(tid);
        }
    }
    rebuild(b, wid);
    switch_tab(b, tid);
}

/// Take a tab out of its window's split view (closes the split when one tab would be left).
pub fn remove(b: &B, tid: u32) {
    let Some(wid) = ({
        let mut br = b.borrow_mut();
        br.wins.iter_mut().find(|w| w.split.contains(&tid)).map(|w| {
            w.split.retain(|t| *t != tid);
            w.id
        })
    }) else {
        return;
    };
    rebuild(b, wid);
}

pub fn close(b: &B, wid: u32) {
    if let Some(w) = b.borrow_mut().wins.iter_mut().find(|w| w.id == wid) {
        w.split.clear();
    }
    rebuild(b, wid);
}

/// Ctrl+Alt+S: close the split, or open a new tab beside the current one.
pub fn toggle(b: &B) {
    let (wid, active, on) = {
        let br = b.borrow();
        (br.cur, br.active, !win_split(&br, br.cur).is_empty())
    };
    if on {
        close(b, wid);
        return;
    }
    if active == 0 {
        return;
    }
    let v = open_tab(b, NewTab { background: true, win: Some(wid), opener: None, ..Default::default() });
    let id = b.borrow().tabs.iter().find(|t| t.view == v).map(|t| t.id);
    if let Some(id) = id {
        // right after the current tab
        move_tab(b, id, active, true);
        add(b, wid, id, false);
        focus_url(b);
    }
}

/// Light up one part of the drop zone ("left", "mid", "right"), or none.
pub fn zone_hot(ui: &Ui, which: Option<&str>) {
    let mut c = ui.drop_zone.first_child();
    while let Some(z) = c {
        if Some(z.widget_name().as_str()) == which {
            z.add_css_class("mb-hot");
        } else {
            z.remove_css_class("mb-hot");
        }
        c = z.next_sibling();
    }
}

fn zone_at(ui: &Ui, x: f64) -> &'static str {
    let w = ui.drop_zone.width().max(1) as f64;
    let edge = (w * 0.25).min(260.0);
    if x < edge {
        "left"
    } else if x > w - edge {
        "right"
    } else {
        "mid"
    }
}

/// The drop zone over the page: left / right edge = split view, middle = a window of its own
/// (a tab from another window just moves here).
pub fn wire_drop_zone(b: &B, wid: u32, ui: &Rc<Ui>) {
    let dt = gtk::DropTarget::new(u32::static_type(), gdk::DragAction::MOVE);
    {
        let ui = ui.clone();
        dt.connect_motion(move |_, x, _| {
            zone_hot(&ui, Some(zone_at(&ui, x)));
            gdk::DragAction::MOVE
        });
    }
    {
        let ui = ui.clone();
        dt.connect_leave(move |_| zone_hot(&ui, None));
    }
    {
        let ui = ui.clone();
        let b = b.clone();
        dt.connect_drop(move |_, v, x, _| {
            let Ok(from) = v.get::<u32>() else { return false };
            let zone = zone_at(&ui, x);
            zone_hot(&ui, None);
            b.borrow_mut().drag.taken = true;
            let b = b.clone();
            glib::idle_add_local_once(move || {
                let src = tab_win(&b.borrow(), from);
                match zone {
                    "mid" => {
                        if src == Some(wid) {
                            move_to_window(&b, from, None, None);
                        } else {
                            move_to_window(&b, from, Some(wid), None);
                        }
                    }
                    side => {
                        if src != Some(wid) {
                            move_to_window(&b, from, Some(wid), None);
                        }
                        add(&b, wid, from, side == "left");
                    }
                }
            });
            true
        });
    }
    ui.drop_zone.add_controller(dt);
}
