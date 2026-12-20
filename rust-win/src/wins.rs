//! More than one window (tab drag-out, New Window). Like Electron's `cur` / `use(w)`: the fields of `Br` that
//! belong to a window are those of the *current* window; the other windows wait in `Br.others` and are swapped
//! in (`use_win`) before anything of theirs is handled. Chrome views of window 1 are named "tabs", "toolbar",
//! ... as before; those of window N are "toolbar@N" (`sname`), so messages and late answers find their window.

use super::*;
use tao::event_loop::EventLoopWindowTarget;

pub struct WinPart {
    pub wid: u32,
    pub win: Window,
    pub tabs_v: WebView,
    pub tool_v: WebView,
    pub status_v: WebView,
    pub overlay_v: WebView,
    pub tabs: Vec<Tab>,
    pub active: u32,
    pub mode: Option<String>,
    pub overlay_rect: (f64, f64, f64, f64),
    pub suggest: Vec<Value>,
    pub sel: i64,
    pub typed: String,
    pub lock_v: Option<WebView>,
}

/// What to do once the event loop can make windows: (tab to move into it or None for a new tab, x, y in screen pixels)
pub struct NewWin {
    pub tab: Option<u32>,
    pub at: Option<(f64, f64)>,
    pub urls: Vec<Value>,
    /// a new window that starts with a private tab
    pub private: bool,
}

thread_local! {
    pub static PENDING: RefCell<Vec<NewWin>> = const { RefCell::new(Vec::new()) };
    static LAST_FOCUS: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
}

pub fn sname(base: &str, wid: u32) -> String {
    if wid <= 1 { base.to_string() } else { format!("{base}@{wid}") }
}

/// "toolbar@3" -> ("toolbar", 3); "toolbar" -> ("toolbar", 1); tab sources -> (src, 0)
pub fn split_src(src: &str) -> (&str, u32) {
    if src.starts_with("tab:") {
        return (src, 0);
    }
    match src.split_once('@') {
        Some((a, n)) => (a, n.parse().unwrap_or(1)),
        None => (src, 1),
    }
}

fn swap(br: &mut Br, p: &mut WinPart) {
    std::mem::swap(&mut br.wid, &mut p.wid);
    std::mem::swap(&mut br.win, &mut p.win);
    std::mem::swap(&mut br.tabs_v, &mut p.tabs_v);
    std::mem::swap(&mut br.tool_v, &mut p.tool_v);
    std::mem::swap(&mut br.status_v, &mut p.status_v);
    std::mem::swap(&mut br.overlay_v, &mut p.overlay_v);
    std::mem::swap(&mut br.tabs, &mut p.tabs);
    std::mem::swap(&mut br.active, &mut p.active);
    std::mem::swap(&mut br.mode, &mut p.mode);
    std::mem::swap(&mut br.overlay_rect, &mut p.overlay_rect);
    std::mem::swap(&mut br.suggest, &mut p.suggest);
    std::mem::swap(&mut br.sel, &mut p.sel);
    std::mem::swap(&mut br.typed, &mut p.typed);
    std::mem::swap(&mut br.lock_v, &mut p.lock_v);
}

/// Make window `wid` the current one (false: there is no such window).
pub fn use_win(b: &B, wid: u32) -> bool {
    let mut br = b.borrow_mut();
    if br.wid == wid {
        return true;
    }
    let Some(i) = br.others.iter().position(|p| p.wid == wid) else { return false };
    let mut p = br.others.remove(i);
    swap(&mut br, &mut p);
    br.others.push(p);
    true
}

/// Run `f` with window `wid` current, then go back to the window that was current.
pub fn in_win<R>(b: &B, wid: u32, f: impl FnOnce() -> R) -> Option<R> {
    let was = b.borrow().wid;
    if !use_win(b, wid) {
        return None;
    }
    let r = f();
    use_win(b, was);
    Some(r)
}

pub fn all_wids(b: &B) -> Vec<u32> {
    let br = b.borrow();
    let mut v = vec![br.wid];
    v.extend(br.others.iter().map(|p| p.wid));
    v.sort();
    v
}

/// `f` once for every window (each made current in turn).
pub fn for_each(b: &B, mut f: impl FnMut()) {
    for w in all_wids(b) {
        in_win(b, w, &mut f);
    }
}

/// The window that holds tab `id`.
pub fn owner_of_tab(b: &B, id: u32) -> Option<u32> {
    let br = b.borrow();
    if br.tabs.iter().any(|t| t.id == id) {
        return Some(br.wid);
    }
    br.others.iter().find(|p| p.tabs.iter().any(|t| t.id == id)).map(|p| p.wid)
}

/// Make the window a message / event belongs to current.
pub fn route(b: &B, src: &str) {
    if let Some(id) = src.strip_prefix("tab:").and_then(|n| n.parse::<u32>().ok()) {
        if let Some(w) = owner_of_tab(b, id) {
            use_win(b, w);
        }
        return;
    }
    let (_, w) = split_src(src);
    use_win(b, w);
}

pub fn route_window(b: &B, id: tao::window::WindowId) -> bool {
    let w = {
        let br = b.borrow();
        if br.win.id() == id { Some(br.wid) } else { br.others.iter().find(|p| p.win.id() == id).map(|p| p.wid) }
    };
    match w {
        Some(w) => use_win(b, w),
        None => false,
    }
}

pub fn focused(b: &B) {
    LAST_FOCUS.with(|f| f.set(b.borrow().wid));
}

/// The window the user last used (menus from the system, another start of the program).
pub fn use_focused(b: &B) {
    let w = LAST_FOCUS.with(|f| f.get());
    if !use_win(b, w) {
        LAST_FOCUS.with(|f| f.set(b.borrow().wid));
    }
}

/// A view of any window by its source name (late answers to a page).
pub fn view_any(b: &B, src: &str) -> Option<WebView> {
    let (base, w) = split_src(src);
    if w == 0 {
        let id = src.strip_prefix("tab:")?.parse::<u32>().ok()?;
        let br = b.borrow();
        return br.tabs.iter().chain(br.others.iter().flat_map(|p| p.tabs.iter())).find(|t| t.id == id).and_then(|t| t.view.clone());
    }
    let br = b.borrow();
    let pick = |tabs_v: &WebView, tool_v: &WebView, status_v: &WebView, overlay_v: &WebView, lock_v: &Option<WebView>| -> Option<WebView> {
        match base {
            "tabs" => Some(tabs_v.clone()),
            "toolbar" => Some(tool_v.clone()),
            "status" => Some(status_v.clone()),
            "overlay" => Some(overlay_v.clone()),
            "lock" => lock_v.clone(),
            _ => None,
        }
    };
    if br.wid == w {
        return pick(&br.tabs_v, &br.tool_v, &br.status_v, &br.overlay_v, &br.lock_v);
    }
    let p = br.others.iter().find(|p| p.wid == w)?;
    pick(&p.tabs_v, &p.tool_v, &p.status_v, &p.overlay_v, &p.lock_v)
}

/// Every tab of every window: (window, url, title, pinned, custom title, group, private)
pub fn all_tabs(br: &Br) -> Vec<(u32, &Tab)> {
    let mut v: Vec<(u32, &Tab)> = br.tabs.iter().map(|t| (br.wid, t)).collect();
    for p in &br.others {
        v.extend(p.tabs.iter().map(|t| (p.wid, t)));
    }
    v.sort_by_key(|(w, _)| *w);
    v
}

/// A window with its chrome views (no tabs yet).
pub fn build(target: &EventLoopWindowTarget<Ev>, b: &B, wid: u32, at: Option<(f64, f64)>, size: Option<(f64, f64)>) -> Option<WinPart> {
    let (root, frameless, proxy, icon) = {
        let br = b.borrow();
        (br.root.clone(), br.frameless, br.proxy.clone(), s_str(&br.settings, "appearance.icon"))
    };
    let (w0, h0) = size.unwrap_or((1280.0, 820.0));
    let prof = extra::profile_info(&extra::profile_id());
    let title = if extra::profile_id() == "default" { "mbrowser".to_string() } else { format!("mbrowser - {}", prof["name"].as_str().unwrap_or("")) };
    let mut wb = WindowBuilder::new().with_title(title).with_decorations(!frameless).with_inner_size(LogicalSize::new(w0, h0)).with_min_inner_size(LogicalSize::new(480.0, 360.0));
    if let Some((x, y)) = at {
        wb = wb.with_position(tao::dpi::PhysicalPosition::new(x, y));
    }
    if let Some(icon) = png_icon(&icon_png(&root, &icon)) {
        wb = wb.with_window_icon(Some(icon));
    }
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowBuilderExtWindows;
        wb = wb.with_undecorated_shadow(true);
    }
    let window = wb.build(target).ok()?;
    let s0 = window.inner_size().to_logical::<f64>(window.scale_factor());
    let (w, h) = (s0.width, s0.height);
    let mut br = b.borrow_mut();
    let ctx = &mut br.ctx;
    let mut mk = |src: &str, url: &str, r: Rect, vis: bool| make_view_raw(ctx, &window, &proxy, &root, None, &sname(src, wid), url, false, true, r, vis, None);
    let tabs_v = mk("tabs", "my://chrome/ui.html?part=tabs", rect(0.0, 0.0, w, TAB_H), true);
    let tool_v = mk("toolbar", "my://chrome/ui.html?part=toolbar", rect(0.0, TAB_H, w, TOOL_H), true);
    let status_v = mk("status", "my://chrome/ui.html?part=status", rect(0.0, h - STATUS_H, w, STATUS_H), true);
    let overlay_v = mk("overlay", "my://chrome/overlay.html", rect(0.0, 0.0, 10.0, 10.0), false);
    Some(WinPart {
        wid,
        win: window,
        tabs_v,
        tool_v,
        status_v,
        overlay_v,
        tabs: vec![],
        active: 0,
        mode: None,
        overlay_rect: (0.0, 0.0, 10.0, 10.0),
        suggest: vec![],
        sel: -1,
        typed: String::new(),
        lock_v: None,
    })
}

/// Called from the event loop (which can make windows): open the windows asked for meanwhile.
pub fn open_pending(target: &EventLoopWindowTarget<Ev>, b: &B) {
    let reqs: Vec<NewWin> = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    for r in reqs {
        open(target, b, r);
    }
}

pub fn has_pending() -> bool {
    PENDING.with(|p| !p.borrow().is_empty())
}

pub fn request(r: NewWin) {
    PENDING.with(|p| p.borrow_mut().push(r));
}

fn open(target: &EventLoopWindowTarget<Ev>, b: &B, r: NewWin) {
    let from = b.borrow().wid;
    // the moved tab must exist (and its window keep at least one other tab, or it would just move the window)
    if let Some(t) = r.tab {
        if owner_of_tab(b, t).is_none() {
            return;
        }
    }
    let size = {
        let br = b.borrow();
        let s = br.win.inner_size().to_logical::<f64>(br.win.scale_factor());
        Some((s.width, s.height))
    };
    let wid = {
        let mut br = b.borrow_mut();
        br.next_wid += 1;
        br.next_wid
    };
    let at = r.at.map(|(x, y)| (x - 120.0, y - 18.0));
    let Some(part) = build(target, b, wid, at, size) else { return };
    b.borrow_mut().others.push(part);
    match r.tab {
        Some(t) => {
            if let Some(w) = owner_of_tab(b, t) {
                use_win(b, w);
                move_tab(b, t, wid);
            }
        }
        None => {
            use_win(b, wid);
            if r.urls.is_empty() {
                new_tab(b, None, r.private, false);
            } else {
                restore_tabs(b, &r.urls);
            }
        }
    }
    use_win(b, wid);
    layout(b);
    focused(b);
    let _ = from;
    push(b);
}

/// Tabs from a saved session into the current window.
pub fn restore_tabs(b: &B, saved: &[Value]) {
    for t in saved {
        if let Some(u) = t["url"].as_str() {
            // no view yet: it is made (and the page loaded) when the tab is first shown
            let id = crate::add_pending_tab(b, u, t["name"].as_str().unwrap_or(""));
            with_tab(b, id, |x| {
                x.pinned = t["pinned"].as_bool().unwrap_or(false);
                x.custom = t["title"].as_str().map(|s| s.to_string());
                x.group = t["group"].as_str().map(|s| s.to_string());
            });
        }
    }
    let first = b.borrow().tabs.first().map(|t| t.id);
    if let Some(f) = first {
        switch_tab(b, f);
    }
}

fn reparent(v: &WebView, win: &Window) {
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        use wry::WebViewExtWindows;
        let _ = v.reparent(win.hwnd());
    }
    #[cfg(target_os = "linux")]
    {
        use wry::WebViewExtUnix;
        let fx = fixed_for(win);
        let _ = v.reparent(&fx);
    }
}

/// Move tab `id` from the current window into window `to` (the source window closes when it empties).
pub fn move_tab(b: &B, id: u32, to: u32) {
    let from = b.borrow().wid;
    if from == to {
        return;
    }
    let Some(pos) = b.borrow().tabs.iter().position(|t| t.id == id) else { return };
    let tab = b.borrow_mut().tabs.remove(pos);
    if let Some(v) = &tab.view {
        let _ = v.set_visible(false);
    }
    // the source window: another tab becomes active, or the window goes
    let empty = b.borrow().tabs.is_empty();
    if !empty && b.borrow().active == id {
        let next = {
            let br = b.borrow();
            br.tabs.get(pos.min(br.tabs.len() - 1)).map(|t| t.id)
        };
        if let Some(n) = next {
            switch_tab(b, n);
        }
    }
    push(b);
    use_win(b, to);
    {
        let br = b.borrow();
        if let Some(v) = &tab.view {
            reparent(v, &br.win);
        }
    }
    b.borrow_mut().tabs.push(tab);
    switch_tab(b, id);
    raise_overlay(b);
    push(b);
    schedule_save(b);
    if empty {
        close_window(b, from);
        use_win(b, to);
    }
}

/// Close window `wid` and its tabs (the program ends with its last window).
pub fn close_window(b: &B, wid: u32) {
    if b.borrow().others.is_empty() {
        save_all(&b.borrow());
        quit();
        return;
    }
    if !use_win(b, wid) {
        return;
    }
    let tabs: Vec<Tab> = std::mem::take(&mut b.borrow_mut().tabs);
    for t in tabs {
        if is_web(&t.url) && !t.private {
            b.borrow_mut().closed.push(t.url.clone());
        }
        if let Some(v) = t.view {
            dl::park(v);
        }
    }
    // swap another window in and drop this one
    let mut part = b.borrow_mut().others.remove(0);
    {
        let mut br = b.borrow_mut();
        swap(&mut br, &mut part);
    }
    let _ = part.win.set_visible(false);
    #[cfg(target_os = "linux")]
    FIXED.with(|f| f.borrow_mut().remove(&part.win.id()));
    drop(part);
    focused(b);
    schedule_save(b);
}

/// Is the screen point over another window's tab strip? -> that window
pub fn strip_at(b: &B, x: f64, y: f64) -> Option<u32> {
    let br = b.borrow();
    let hit = |win: &Window| -> bool {
        let Ok(p) = win.inner_position() else { return false };
        let s = win.inner_size();
        let sf = win.scale_factor();
        let (px, py) = (p.x as f64, p.y as f64);
        x >= px && x <= px + s.width as f64 && y >= py - 8.0 && y <= py + (TAB_H + 8.0) * sf
    };
    br.others.iter().find(|p| hit(&p.win)).map(|p| p.wid)
}

#[cfg(target_os = "linux")]
pub fn fixed_for(win: &Window) -> gtk::Fixed {
    use gtk::prelude::*;
    use tao::platform::unix::WindowExtUnix;
    FIXED.with(|f| {
        f.borrow_mut()
            .entry(win.id())
            .or_insert_with(|| {
                let fx = gtk::Fixed::new();
                fx.set_vexpand(true);
                fx.set_hexpand(true);
                let vbox = win.default_vbox().expect("no vbox");
                vbox.pack_start(&fx, true, true, 0);
                fx.show_all();
                fx
            })
            .clone()
    })
}

/// The page views of every window.
pub fn all_views(b: &B) -> Vec<WebView> {
    all_tabs(&b.borrow()).into_iter().filter_map(|(_, t)| t.view.clone()).collect()
}

/// The chrome of every window shows the new state (settings, theme ...).
pub fn push_all(b: &B) {
    for_each(b, || push(b));
}
