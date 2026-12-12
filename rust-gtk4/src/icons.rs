//! Icons drawn with cairo in the widget's own text colour, so they show whatever icon theme the desktop uses
//! (many themes lack the "-symbolic" names GTK 4 asks for).
//!
//! Each icon is a list of paths on a 24×24 grid, stroked 2 units wide; "F " in front fills the path instead.
//! Commands (absolute coordinates): M x y, L x y, C x1 y1 x2 y2 x y, Z, O cx cy r (circle),
//! R cx cy r a1 a2 (arc, degrees, clockwise from +x).
//! The icon a widget shows is its widget name, so `set` only renames and redraws it.

use gtk::prelude::*;
use gtk::cairo;

const STAR: &str = "M 12 2.8 L 14.53 9.32 L 21.51 9.71 L 16.09 14.13 L 17.88 20.89 L 12 17.1 L 6.12 20.89 L 7.91 14.13 L 2.49 9.71 L 9.47 9.32 Z";
const SHIELD: &str = "M 12 21.5 C 7 20 4 17.5 4 13 L 4 6 L 12 2.5 L 20 6 L 20 13 C 20 17.5 17 20 12 21.5 Z";
const SPEAKER: &str = "M 3.5 9 L 7.5 9 L 12.5 5 L 12.5 19 L 7.5 15 L 3.5 15 Z";

fn def(name: &str) -> &'static [&'static str] {
    match name {
        "back" => &["M 19 12 L 5 12", "M 11.5 18.5 L 5 12 L 11.5 5.5"],
        "forward" => &["M 5 12 L 19 12", "M 12.5 5.5 L 19 12 L 12.5 18.5"],
        "reload" => &["R 12 12 8.5 5 300", "M 20.5 3.5 L 20.5 8.5 L 15.5 8.5"],
        "stop" | "x" => &["M 6.5 6.5 L 17.5 17.5", "M 17.5 6.5 L 6.5 17.5"],
        "home" => &["M 3.5 10.5 L 12 3.5 L 20.5 10.5 L 20.5 20.5 L 14.5 20.5 L 14.5 14.5 L 9.5 14.5 L 9.5 20.5 L 3.5 20.5 Z"],
        "shield-on" => &[SHIELD, "M 8.5 12 L 11 14.5 L 15.5 10"],
        "shield-off" => &[SHIELD, "M 3 3 L 21 21"],
        "star" => &[STAR],
        "star-on" => &["F M 12 2.8 L 14.53 9.32 L 21.51 9.71 L 16.09 14.13 L 17.88 20.89 L 12 17.1 L 6.12 20.89 L 7.91 14.13 L 2.49 9.71 L 9.47 9.32 Z", STAR],
        "download" => &["M 12 3.5 L 12 15", "M 7 10 L 12 15 L 17 10", "M 4.5 20.5 L 19.5 20.5"],
        "menu" => &["M 4 6.5 L 20 6.5", "M 4 12 L 20 12", "M 4 17.5 L 20 17.5"],
        "reader" => &["M 5.5 3.5 L 18.5 3.5 L 18.5 20.5 L 5.5 20.5 Z", "M 9 8 L 15 8", "M 9 12 L 15 12", "M 9 16 L 13 16"],
        "plus" => &["M 12 5 L 12 19", "M 5 12 L 19 12"],
        "folder" => &["M 3 7 L 3 18.5 L 21 18.5 L 21 8.5 L 11.5 8.5 L 9.5 5.5 L 3 5.5 Z"],
        "folder-down" => &["M 3 7 L 3 18.5 L 21 18.5 L 21 8.5 L 11.5 8.5 L 9.5 5.5 L 3 5.5 Z", "M 12 11 L 12 16", "M 9.5 13.5 L 12 16 L 14.5 13.5"],
        "lock" => &["M 5.5 11 L 18.5 11 L 18.5 20.5 L 5.5 20.5 Z", "M 8.5 11 L 8.5 8 R 12 8 3.5 180 360 L 15.5 11"],
        "warn" => &["M 12 3.5 L 21.5 20 L 2.5 20 Z", "M 12 9.5 L 12 13.5", "M 12 16.8 L 12 17"],
        "search" => &["O 10.5 10.5 6.5", "M 15.5 15.5 L 20.5 20.5"],
        "info" => &["O 12 12 8.5", "M 12 11 L 12 16.5", "M 12 7.8 L 12 8"],
        "globe" => &["O 12 12 8.5", "M 3.5 12 L 20.5 12", "M 12 3.5 C 8.8 7 8.8 17 12 20.5", "M 12 3.5 C 15.2 7 15.2 17 12 20.5"],
        "private" => &["M 3 10.5 L 21 10.5", "M 6 10.5 L 8 4.5 L 16 4.5 L 18 10.5", "O 7.5 16 3", "O 16.5 16 3", "M 10.5 16 L 13.5 16"],
        "volume" => &[SPEAKER, "M 15.5 9 C 17 10.5 17 13.5 15.5 15", "M 18.5 6.5 C 21.5 9.5 21.5 14.5 18.5 17.5"],
        "muted" => &[SPEAKER, "M 16 9.5 L 21 14.5", "M 21 9.5 L 16 14.5"],
        "up" => &["M 6 15 L 12 9 L 18 15"],
        "down" => &["M 6 9 L 12 15 L 18 9"],
        "go" => &["M 5 12 L 19 12", "M 12.5 5.5 L 19 12 L 12.5 18.5"],
        "history" => &["O 12 12 8.5", "M 12 7 L 12 12 L 15.5 14"],
        "key" => &["O 8 15 4", "M 11 12 L 20 3", "M 16.5 6.5 L 19 9", "M 14 9 L 16 11"],
        // the start page's tab icons (pages/start.html IC)
        "sb-bookmarks" => &["M 7 4 L 17 4 R 17 5 1 270 360 L 18 20 L 12 16 L 6 20 L 6 5 R 7 5 1 180 270 Z"],
        "sb-history" => &["O 12 12 8.5", "M 12 7.5 L 12 12 L 15 14"],
        "sb-notes" => &["M 6 3.8 L 14.5 3.8 L 18 7.3 L 18 20 L 6 20 Z", "M 9 11.5 L 15 11.5", "M 9 15.5 L 15 15.5"],
        "sb-dashboard" => &["M 3 3 L 11 3 L 11 11 L 3 11 Z", "M 13 3 L 21 3 L 21 11 L 13 11 Z", "M 3 13 L 11 13 L 11 21 L 3 21 Z", "M 13 13 L 21 13 L 21 21 L 13 21 Z"],
        "settings" => &["O 12 12 3", "O 12 12 7", "M 12 2.5 L 12 5", "M 12 19 L 12 21.5", "M 2.5 12 L 5 12", "M 19 12 L 21.5 12", "M 5.3 5.3 L 7 7", "M 17 17 L 18.7 18.7", "M 5.3 18.7 L 7 17", "M 17 7 L 18.7 5.3"],
        "tablist" => &["M 3.5 5.5 L 20.5 5.5 L 20.5 18.5 L 3.5 18.5 Z", "M 8.5 10.5 L 12 14 L 15.5 10.5"],
        "tab" => &["M 3.5 5.5 L 20.5 5.5 L 20.5 18.5 L 3.5 18.5 Z", "M 3.5 9.5 L 20.5 9.5"],
        "win-min" => &["M 6 12 L 18 12"],
        "win-max" => &["M 6 6 L 18 6 L 18 18 L 6 18 Z"],
        "win-restore" => &["M 6 9 L 15 9 L 15 18 L 6 18 Z", "M 9 6 L 18 6 L 18 15"],
        "win-close" => &["M 6.5 6.5 L 17.5 17.5", "M 17.5 6.5 L 6.5 17.5"],
        _ => &["O 12 12 3"],
    }
}

fn path(cr: &cairo::Context, d: &str) {
    let t: Vec<&str> = d.split([' ', ',']).filter(|s| !s.is_empty()).collect();
    let n = |i: usize| t.get(i).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let mut i = 0;
    while i < t.len() {
        match t[i] {
            "M" => {
                cr.move_to(n(i + 1), n(i + 2));
                i += 3;
            }
            "L" => {
                cr.line_to(n(i + 1), n(i + 2));
                i += 3;
            }
            "C" => {
                cr.curve_to(n(i + 1), n(i + 2), n(i + 3), n(i + 4), n(i + 5), n(i + 6));
                i += 7;
            }
            "Z" => {
                cr.close_path();
                i += 1;
            }
            "O" => {
                cr.new_sub_path();
                cr.arc(n(i + 1), n(i + 2), n(i + 3), 0.0, std::f64::consts::TAU);
                cr.close_path();
                i += 4;
            }
            "R" => {
                cr.arc(n(i + 1), n(i + 2), n(i + 3), n(i + 4).to_radians(), n(i + 5).to_radians());
                i += 6;
            }
            _ => i += 1,
        }
    }
}

fn draw(a: &gtk::DrawingArea, cr: &cairo::Context, w: i32, h: i32) {
    let name = a.widget_name();
    let c = a.color();
    cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
    let s = w.min(h) as f64 / 24.0;
    cr.translate((w as f64 - 24.0 * s) / 2.0, (h as f64 - 24.0 * s) / 2.0);
    cr.scale(s, s);
    cr.set_line_width(if name.starts_with("win-") { 1.5 } else { 2.0 });
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    for seg in def(&name) {
        cr.new_path();
        match seg.strip_prefix("F ") {
            Some(d) => {
                path(cr, d);
                let _ = cr.fill();
            }
            None => {
                path(cr, seg);
                let _ = cr.stroke();
            }
        }
    }
}

/// A drawn icon of `size` pixels.
pub fn icon(name: &str, size: i32) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.set_content_width(size);
    a.set_content_height(size);
    a.set_widget_name(name);
    a.add_css_class("mb-ico");
    a.set_halign(gtk::Align::Center);
    a.set_valign(gtk::Align::Center);
    a.set_can_target(false);
    a.set_draw_func(draw);
    a
}

/// A flat button showing a drawn icon.
pub fn button(name: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::new();
    b.set_child(Some(&icon(name, 16)));
    b.add_css_class("flat");
    b.set_tooltip_text(Some(tip));
    b.set_valign(gtk::Align::Center);
    b
}

/// Change the icon a drawn icon (or a button holding one) shows.
pub fn set(w: &impl IsA<gtk::Widget>, name: &str) {
    let w = w.as_ref();
    let target = if w.is::<gtk::DrawingArea>() { Some(w.clone()) } else { w.first_child() };
    if let Some(t) = target {
        if t.widget_name() != name {
            t.set_widget_name(name);
            t.queue_draw();
        }
    }
}
