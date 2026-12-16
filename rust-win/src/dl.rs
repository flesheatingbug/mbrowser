//! Downloads on Windows, straight on WebView2's DownloadStarting (wry's handler only reports start and end).
//! We set the file path, hide Edge's own download bubble, report bytes as they arrive, resume a download that
//! was interrupted when WebView2 says it can be resumed, and keep the operation so Pause / Resume / Cancel work.

use super::*;

/// A line in `mbrowser.log` in the profile folder (Main menu > More Tools > Open log file); kept under 2 MB.
pub fn log(msg: &str) {
    use std::io::Write;
    let f = data_dir().join("mbrowser.log");
    if std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0) > 2_000_000 {
        let _ = std::fs::rename(&f, f.with_extension("old.log"));
    }
    if let Ok(mut h) = std::fs::OpenOptions::new().create(true).append(true).open(&f) {
        let secs = now_ms() / 1000;
        let _ = writeln!(h, "{:02}:{:02}:{:02} {msg}", (secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    }
    if debug() {
        eprintln!("{msg}");
    }
}

pub fn log_path() -> PathBuf {
    data_dir().join("mbrowser.log")
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{BytesReceivedChangedEventHandler, DownloadStartingEventHandler, GetCookiesCompletedHandler, StateChangedEventHandler};
    use wry::WebViewExtWindows;

    thread_local! {
        static OPS: RefCell<HashMap<String, ICoreWebView2DownloadOperation>> = RefCell::new(HashMap::new());
        /// web views of closed / renewed tabs, kept (hidden) while a download runs: WebView2 cancels the
        /// downloads of a web view when it is destroyed (they showed as "Cancelled" in Edge's list)
        /// downloads mbrowser finished itself from WebView2's temporary file (their later "cancelled" is ours)
        static RESCUED: RefCell<std::collections::HashSet<String>> = RefCell::new(std::collections::HashSet::new());
        static PARKED: RefCell<Vec<std::rc::Rc<wry::WebView>>> = const { RefCell::new(Vec::new()) };
    }

    pub fn park(v: std::rc::Rc<wry::WebView>) {
        let _ = v.set_visible(false);
        if OPS.with(|m| m.borrow().is_empty()) {
            drop(v);
        } else {
            log("keeping a closed tab's web view until the downloads finish");
            PARKED.with(|p| p.borrow_mut().push(v));
        }
    }

    fn unpark_if_idle() {
        if OPS.with(|m| m.borrow().is_empty()) {
            let gone = PARKED.with(|p| std::mem::take(&mut *p.borrow_mut()));
            if !gone.is_empty() {
                log(&format!("downloads done, closing {} kept web view(s)", gone.len()));
            }
            drop(gone);
        }
    }

    /// The file is complete but WebView2 never moved it into place: find it and put it there ourselves.
    fn rescue(target: &str, url: &str, total: u64) -> Result<&'static str, String> {
        let target = std::path::Path::new(target);
        if std::fs::metadata(target).map(|m| m.len() == total).unwrap_or(false) {
            return Ok("already there");
        }
        let dir = target.parent().ok_or("no folder")?;
        // Chromium writes "<name>.crdownload" or "Unconfirmed <n>.crdownload" next to the target
        let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
        for e in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("crdownload") {
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            if m.len() != total {
                continue;
            }
            let t = m.modified().unwrap_or(std::time::UNIX_EPOCH);
            if best.as_ref().map_or(true, |(bt, _)| t > *bt) {
                best = Some((t, p));
            }
        }
        let (_, tmp) = best.ok_or("no finished temporary file found")?;
        std::fs::copy(&tmp, target).map_err(|e| e.to_string())?;
        let host = url.split('?').next().unwrap_or("");
        let _ = std::fs::write(format!("{}:Zone.Identifier", target.display()), format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={host}\r\n"));
        Ok("copied")
    }

    fn bytes(op: &ICoreWebView2DownloadOperation) -> (i64, i64) {
        let (mut got, mut total) = (0i64, 0i64);
        unsafe {
            let _ = op.BytesReceived(&mut got);
            let _ = op.TotalBytesToReceive(&mut total);
        }
        (got, total.max(0))
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn start(args: &ICoreWebView2DownloadStartingEventArgs, op: &ICoreWebView2DownloadOperation, url: &str, suggested: &std::path::Path, path: PathBuf, p: &EventLoopProxy<Ev>, _core9: Option<ICoreWebView2_9>) -> windows::core::Result<()> {
        let url = url.to_string();
        let op = op.clone();
        let key = path.to_string_lossy().to_string();
        {
            let mut mime = windows::core::PWSTR::null();
            let _ = op.MimeType(&mut mime);
            let mut cd = windows::core::PWSTR::null();
            let _ = op.ContentDisposition(&mut cd);
            let (_, total) = bytes(&op);
            log(&format!("download start {url} suggested={} -> {key} mime={} disposition={} size={total}", suggested.display(), webview2_com::take_pwstr(mime), webview2_com::take_pwstr(cd)));
        }
        args.SetResultFilePath(&windows::core::HSTRING::from(key.as_str()))?;
        args.SetHandled(true)?;
        OPS.with(|m| m.borrow_mut().insert(key.clone(), op.clone()));
        let _ = p.send_event(Ev::DlStart { url: url.clone(), path: path.clone() });

        // progress, at most every 250 ms
        let p2 = p.clone();
        let k2 = key.clone();
        let last = std::cell::Cell::new(0u64);
        let asked = std::rc::Rc::new(std::cell::Cell::new(false));
        let asked_poll = asked.clone();
        let held_since = std::cell::Cell::new(0u64);
        let mut tok = 0i64;
        let _ = op.add_BytesReceivedChanged(
            &BytesReceivedChangedEventHandler::create(Box::new(move |op, _| {
                let Some(op) = op else { return Ok(()) };
                let now = now_ms();
                let (got, total) = bytes(&op);
                // all bytes are in but WebView2 holds the file (a check it wants the user to answer):
                // show its own download list, where the user can keep it
                if total > 0 && got >= total && !asked.get() {
                    asked.set(true);
                    log(&format!("download all bytes in ({got}) {k2}"));
                }
                if now - last.get() >= 250 {
                    last.set(now);
                    let _ = p2.send_event(Ev::DlProgress { path: k2.clone(), received: got, total, state: "progressing".into() });
                }
                Ok(())
            })),
            &mut tok,
        );

        // the end, or an interruption: resume where WebView2 allows it (a few times), else report it.
        // The same check runs from StateChanged and from a 500 ms poll: after a Save dialog (deferral) WebView2
        // sent no events at all for the operation, so the list stayed at "0 B / ?" though the file was saved.
        let p3 = p.clone();
        let k3 = key.clone();
        let tries = std::cell::Cell::new(0u32);
        let seen = std::cell::Cell::new((-1i32, -1i32));
        let check: std::rc::Rc<dyn Fn(&ICoreWebView2DownloadOperation)> = std::rc::Rc::new(move |op: &ICoreWebView2DownloadOperation| {
            let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
            if op.State(&mut st).is_err() || RESCUED.with(|x| x.borrow().contains(&k3)) {
                return;
            }
            let (got, total) = bytes(op);
            let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
            let _ = op.InterruptReason(&mut reason);
            if seen.get() == (st.0, reason.0) {
                if st == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS {
                    let _ = p3.send_event(Ev::DlProgress { path: k3.clone(), received: got, total, state: "progressing".into() });
                }
                return;
            }
            seen.set((st.0, reason.0));
            let mut can = windows::core::BOOL::default();
            let _ = op.CanResume(&mut can);
            log(&format!("download state {} reason={} ({}) canResume={} bytes={got}/{total} {k3}", st.0, reason.0, reason_text(reason), can.as_bool()));
            if st == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED {
                OPS.with(|m| m.borrow_mut().remove(&k3));
                let _ = p3.send_event(Ev::DlProgress { path: k3.clone(), received: got, total: total.max(got), state: "completed".into() });
            } else if st == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED {
                let paused_by_user = reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED;
                let canceled = reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED;
                if paused_by_user {
                    let _ = p3.send_event(Ev::DlProgress { path: k3.clone(), received: got, total, state: "paused".into() });
                } else if !canceled && can.as_bool() && tries.get() < 5 {
                    tries.set(tries.get() + 1);
                    log(&format!("download resume attempt {} {k3}", tries.get()));
                    let _ = op.Resume();
                } else {
                    OPS.with(|m| m.borrow_mut().remove(&k3));
                    let state = if canceled { "cancelled".to_string() } else { format!("interrupted:{}", reason_text(reason)) };
                    let _ = p3.send_event(Ev::DlProgress { path: k3.clone(), received: got, total, state });
                }
            } else {
                let _ = p3.send_event(Ev::DlProgress { path: k3.clone(), received: got, total, state: "progressing".into() });
            }
        });
        let c1 = check.clone();
        let mut tok2 = 0i64;
        let _ = op.add_StateChanged(
            &StateChangedEventHandler::create(Box::new(move |op, _| {
                if let Some(op) = op {
                    c1(&op);
                }
                Ok(())
            })),
            &mut tok2,
        );
        let k4 = key.clone();
        let op4 = op.clone();
        let (url4, p4) = (url.clone(), p.clone());
        let rescue_done: std::sync::Arc<std::sync::Mutex<Option<Result<&'static str, String>>>> = Default::default();
        glib::timeout_add_local(Duration::from_millis(500), move || {
            if !OPS.with(|m| m.borrow().contains_key(&k4)) {
                unpark_if_idle();
                return glib::ControlFlow::Break;
            }
            check(&op4);
            // all bytes in but still "in progress" for 3 s: a WebView2 runtime bug (WebView2Feedback #5638) leaves
            // the finished file under its temporary name and never completes. Finish it ourselves: copy the full
            // temporary file to the chosen name (with the internet zone mark, so Windows still checks it when it
            // is opened), report it done, then cancel WebView2's copy.
            let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
            let _ = op4.State(&mut st);
            let (got, total) = bytes(&op4);
            if st == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS && total > 0 && got >= total {
                let now = now_ms();
                if held_since.get() == 0 {
                    held_since.set(now);
                } else if now - held_since.get() >= 3000 && !asked_poll.get() {
                    asked_poll.set(true);
                    log(&format!("download held 3 s after the last byte, finishing it from the temporary file {k4}"));
                    let (k, u, done) = (k4.clone(), url4.clone(), rescue_done.clone());
                    std::thread::spawn(move || {
                        let r = rescue(&k, &u, total as u64);
                        *done.lock().unwrap() = Some(r);
                    });
                }
            } else {
                held_since.set(0);
            }
            let finished = rescue_done.lock().unwrap().take();
            if let Some(r) = finished {
                match r {
                    Ok(how) => {
                        log(&format!("download finished by mbrowser ({how}) {k4}"));
                        RESCUED.with(|x| x.borrow_mut().insert(k4.clone()));
                        OPS.with(|m| m.borrow_mut().remove(&k4));
                        let _ = p4.send_event(Ev::DlProgress { path: k4.clone(), received: total, total, state: "completed".into() });
                        if how != "already there" {
                            let _ = op4.Cancel();
                        }
                    }
                    Err(e) => log(&format!("download could not be finished from the temporary file: {e} {k4}")),
                }
            }
            if OPS.with(|m| m.borrow().contains_key(&k4)) {
                glib::ControlFlow::Continue
            } else {
                unpark_if_idle();
                glib::ControlFlow::Break
            }
        });
        Ok(())
    }

    pub fn attach(v: &wry::WebView, proxy: &EventLoopProxy<Ev>) {
        unsafe {
            let Ok(core) = v.controller().CoreWebView2() else { return };
            let Ok(core4) = windows::core::Interface::cast::<ICoreWebView2_4>(&core) else { return };
            let core9 = windows::core::Interface::cast::<ICoreWebView2_9>(&core).ok();
            let p = proxy.clone();
            let handler = DownloadStartingEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else { return Ok(()) };
                let op = args.DownloadOperation()?;
                let url = {
                    let mut u = windows::core::PWSTR::null();
                    op.Uri(&mut u)?;
                    webview2_com::take_pwstr(u)
                };
                let suggested = {
                    let mut s = windows::core::PWSTR::null();
                    args.ResultFilePath(&mut s)?;
                    PathBuf::from(webview2_com::take_pwstr(s))
                };
                let name = suggested.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| url.rsplit('/').next().unwrap_or("download").split('?').next().unwrap_or("download").to_string());
                let (ask, dir) = crate::dl_prefs();
                let _ = std::fs::create_dir_all(&dir);
                log(&format!("download folder {dir} (ask {ask}) for {url}"));
                let own = url.starts_with("http://") || url.starts_with("https://");
                if own {
                    // our own downloader (dlown.rs): WebView2's own can stop at 100% for good
                    let (ua, referer) = match &sender {
                        Some(core) => {
                            let mut r = windows::core::PWSTR::null();
                            let _ = core.Source(&mut r);
                            let referer = webview2_com::take_pwstr(r);
                            let ua = core.Settings().ok().and_then(|s| windows::core::Interface::cast::<ICoreWebView2Settings2>(&s).ok()).map(|s2| {
                                let mut u = windows::core::PWSTR::null();
                                let _ = s2.UserAgent(&mut u);
                                webview2_com::take_pwstr(u)
                            }).unwrap_or_default();
                            (ua, referer)
                        }
                        None => (String::new(), String::new()),
                    };
                    let cm = sender.as_ref().and_then(|c| windows::core::Interface::cast::<ICoreWebView2_2>(c).ok()).and_then(|c2| c2.CookieManager().ok());
                    let host = url.split("://").nth(1).unwrap_or("").split(['/', '?', '#']).next().unwrap_or("").split(':').next().unwrap_or("").to_string();
                    let proxy_for = crate::homenet::proxy_for(&host);
                    let deferral = args.GetDeferral()?;
                    let (args2, p2, op2, c92) = (args.clone(), p.clone(), op.clone(), core9.clone());
                    glib::timeout_add_local_once(Duration::from_millis(1), move || {
                        let path = if ask {
                            match rfd::FileDialog::new().set_directory(&dir).set_file_name(&name).save_file() {
                                Some(p) => Some(p),
                                None => {
                                    log(&format!("download cancelled at the Save dialog {url}"));
                                    None
                                }
                            }
                        } else {
                            Some(unique_path(&dir, &name))
                        };
                        let Some(path) = path else {
                            let _ = args2.SetCancel(true);
                            let _ = deferral.Complete();
                            return;
                        };
                        // WebView2 waits (deferral) until our own request has its answer: the file is coming = WebView2
                        // lets go of it; refused (a link that answers only once, as WeTransfer's) = WebView2 keeps
                        // the download it already has going, saved to the same place
                        let (url5, p5, path_wv) = (url.clone(), p2.clone(), path.clone());
                        let decide: crate::dlown::Decide = Box::new(move |ok| {
                            if ok {
                                let _ = args2.SetCancel(true);
                                let _ = deferral.Complete();
                                return false;
                            }
                            let _ = start(&args2, &op2, &url5, &suggested, path_wv, &p5, c92);
                            let _ = deferral.Complete();
                            true
                        });
                        let decide = std::rc::Rc::new(std::cell::RefCell::new(Some(decide)));
                        let spec = crate::dlown::Spec { url: url.clone(), cookie: String::new(), ua, referer, proxy: proxy_for };
                        let Some(cm) = cm else {
                            crate::dlown::begin_with(spec, path, &p2, false, decide.borrow_mut().take());
                            return;
                        };
                        let (spec2, path2, p3, d2) = (spec.clone(), path.clone(), p2.clone(), decide.clone());
                        let h = GetCookiesCompletedHandler::create(Box::new(move |_r, list: Option<ICoreWebView2CookieList>| {
                            let mut spec = spec2.clone();
                            if let Some(list) = list {
                                let mut n = 0u32;
                                let _ = list.Count(&mut n);
                                let mut parts = Vec::new();
                                for i in 0..n {
                                    if let Ok(c) = list.GetValueAtIndex(i) {
                                        let (mut k, mut v) = (windows::core::PWSTR::null(), windows::core::PWSTR::null());
                                        let _ = c.Name(&mut k);
                                        let _ = c.Value(&mut v);
                                        parts.push(format!("{}={}", webview2_com::take_pwstr(k), webview2_com::take_pwstr(v)));
                                    }
                                }
                                spec.cookie = parts.join("; ");
                            }
                            if let Some(d) = d2.borrow_mut().take() {
                                crate::dlown::begin_with(spec, path2.clone(), &p3, false, Some(d));
                            }
                            Ok(())
                        }));
                        if cm.GetCookies(&windows::core::HSTRING::from(url.as_str()), &h).is_err() {
                            if let Some(d) = decide.borrow_mut().take() {
                                crate::dlown::begin_with(spec, path, &p2, false, Some(d));
                            }
                        }
                    });
                    return Ok(());
                }
                if ask {
                    // "Ask where to save each file": a Save dialog, after this event returns (WebView2 waits on the deferral)
                    let deferral = args.GetDeferral()?;
                    let (args2, op2, p2, c92) = (args.clone(), op.clone(), p.clone(), core9.clone());
                    glib::timeout_add_local_once(Duration::from_millis(1), move || {
                        let pick = rfd::FileDialog::new().set_directory(&dir).set_file_name(&name).save_file();
                        match pick {
                            Some(path) => {
                                let _ = start(&args2, &op2, &url, &suggested, path, &p2, c92);
                            }
                            None => {
                                log(&format!("download cancelled at the Save dialog {url}"));
                                let _ = args2.SetCancel(true);
                            }
                        }
                        let _ = deferral.Complete();
                    });
                    return Ok(());
                }
                start(&args, &op, &url, &suggested, unique_path(&dir, &name), &p, core9.clone())
            }));
            let mut tok = 0i64;
            let _ = core4.add_DownloadStarting(&handler, &mut tok);
        }
    }

    fn reason_text(r: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON) -> String {
        let names = [
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_FAILED, "could not write the file"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_ACCESS_DENIED, "no permission to save there"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE, "the disk is full"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NAME_TOO_LONG, "file name too long"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_LARGE, "file too large"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS, "flagged as malicious"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TRANSIENT_ERROR, "temporary file error"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED_BY_POLICY, "blocked by policy"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_SECURITY_CHECK_FAILED, "the security check failed"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_SHORT, "file too short"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_HASH_MISMATCH, "hash mismatch"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED, "network failed"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_TIMEOUT, "network timeout"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED, "network disconnected"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_SERVER_DOWN, "server down"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_INVALID_REQUEST, "invalid request"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FAILED, "server failed"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_NO_RANGE, "server can't resume"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_BAD_CONTENT, "bad content from the server"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNAUTHORIZED, "unauthorized"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CERTIFICATE_PROBLEM, "certificate problem"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FORBIDDEN, "forbidden"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNEXPECTED_RESPONSE, "unexpected response"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CONTENT_LENGTH_MISMATCH, "size mismatch"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CROSS_ORIGIN_REDIRECT, "cross-origin redirect"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_SHUTDOWN, "the browser closed"),
            (COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_DOWNLOAD_PROCESS_CRASHED, "the download process crashed"),
        ];
        names.iter().find(|(c, _)| *c == r).map(|(_, t)| t.to_string()).unwrap_or_else(|| format!("code {}", r.0))
    }

    /// pause / resume / cancel; false when this download is not running here
    pub fn action(path: &str, what: &str) -> bool {
        if crate::dlown::action(path, what) {
            return true;
        }
        let Some(op) = OPS.with(|m| m.borrow().get(path).cloned()) else { return false };
        unsafe {
            let _ = match what {
                "pause" => op.Pause(),
                "resume" => op.Resume(),
                "cancel" => op.Cancel(),
                _ => return false,
            };
        }
        true
    }
}

#[cfg(windows)]
pub use imp::{action, attach, park};

#[cfg(not(windows))]
pub fn park(v: std::rc::Rc<wry::WebView>) {
    let _ = v.set_visible(false);
}

#[cfg(not(windows))]
pub fn attach(_v: &wry::WebView, _proxy: &EventLoopProxy<Ev>) {}

#[cfg(not(windows))]
pub fn action(path: &str, what: &str) -> bool {
    crate::dlown::action(path, what)
}

/// a progress / state report for the download saved at `path`
pub fn progress(b: &B, path: &str, received: i64, total: i64, state: &str) {
    let mut changed_state = false;
    for x in b.borrow_mut().downloads.iter_mut().rev().filter(|x| x["path"].as_str() == Some(path)).take(1) {
        x["received"] = json!(received);
        x["total"] = json!(total);
        let (st, reason) = match state.split_once(':') {
            Some((s, r)) => (s, Some(r.to_string())),
            None => (state, None),
        };
        if x["state"] != st {
            changed_state = true;
        }
        x["state"] = json!(st);
        if let Some(r) = reason {
            x["error"] = json!(format!("Failed: {r}"));
        }
    }
    push(b);
    let _ = changed_state;
}
