//! Background tabs give memory back (Windows). A tab that is hidden asks WebView2 to keep its memory low
//! straight away, and is suspended (scripts and timers stopped, memory freed) once it has stayed hidden for
//! a few minutes, unless it plays sound or is a page on the home network (live dashboards). Showing it again (IsVisible) wakes it up.

use crate::WebView;

/// How long a hidden tab keeps running before it is suspended.
#[cfg(windows)]
const SUSPEND_AFTER: std::time::Duration = std::time::Duration::from_secs(5 * 60);

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;
    use wry::WebViewExtWindows;

    thread_local! {
        /// The views waiting to be suspended, each with the number of its current wait (a newer hide or a show
        /// makes an older timer do nothing).
        static WAITING: RefCell<Vec<(std::rc::Weak<wry::WebView>, u64)>> = const { RefCell::new(Vec::new()) };
        static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
    }

    fn level(v: &WebView, low: bool) {
        unsafe {
            let Ok(core) = v.controller().CoreWebView2() else { return };
            if let Ok(c19) = core.cast::<ICoreWebView2_19>() {
                let _ = c19.SetMemoryUsageTargetLevel(if low { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL });
            }
        }
    }

    fn visible(v: &WebView) -> bool {
        let mut on = windows::core::BOOL(1);
        unsafe {
            let _ = v.controller().IsVisible(&mut on);
        }
        on.as_bool()
    }

    fn playing_audio(v: &WebView) -> bool {
        let mut on = windows::core::BOOL(0);
        unsafe {
            if let Ok(c8) = v.controller().CoreWebView2().and_then(|c| c.cast::<ICoreWebView2_8>()) {
                let _ = c8.IsDocumentPlayingAudio(&mut on);
            }
        }
        on.as_bool()
    }

    fn forget(v: &WebView) -> u64 {
        let n = NEXT.with(|n| {
            let x = n.get();
            n.set(x + 1);
            x
        });
        WAITING.with(|w| {
            let mut w = w.borrow_mut();
            w.retain(|(x, _)| x.upgrade().is_some_and(|x| !Rc::ptr_eq(&x, v)));
        });
        n
    }

    pub fn hidden(v: &WebView) {
        level(v, true);
        let n = forget(v);
        WAITING.with(|w| w.borrow_mut().push((Rc::downgrade(v), n)));
        let weak = Rc::downgrade(v);
        crate::glib::timeout_add_local(SUSPEND_AFTER, move || {
            let Some(v) = weak.upgrade() else { return crate::glib::ControlFlow::Break };
            let current = WAITING.with(|w| w.borrow().iter().any(|(x, k)| *k == n && x.upgrade().is_some_and(|x| Rc::ptr_eq(&x, &v))));
            if !current || visible(&v) {
                return crate::glib::ControlFlow::Break;
            }
            // pages on the home network (Dockhand, Jellyfin, router and NAS consoles) keep their live updates
            if v.url().is_ok_and(|u| crate::homenet::looks_home(&u)) {
                return crate::glib::ControlFlow::Break;
            }
            // sound (music, a call) keeps the tab running; look again later
            if playing_audio(&v) {
                return crate::glib::ControlFlow::Continue;
            }
            forget(&v);
            unsafe {
                if let Ok(c3) = v.controller().CoreWebView2().and_then(|c| c.cast::<ICoreWebView2_3>()) {
                    let h = webview2_com::TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                    let _ = c3.TrySuspend(&h);
                }
            }
            crate::glib::ControlFlow::Break
        });
    }

    pub fn shown(v: &WebView) {
        forget(v);
        level(v, false);
        unsafe {
            if let Ok(c3) = v.controller().CoreWebView2().and_then(|c| c.cast::<ICoreWebView2_3>()) {
                let _ = c3.Resume();
            }
        }
    }
}

/// The tab's view was just hidden (another tab shown, or it opened in the background).
pub fn hidden(v: &WebView) {
    #[cfg(windows)]
    imp::hidden(v);
    #[cfg(not(windows))]
    let _ = v;
}

/// The tab's view is being shown.
pub fn shown(v: &WebView) {
    #[cfg(windows)]
    imp::shown(v);
    #[cfg(not(windows))]
    let _ = v;
}
