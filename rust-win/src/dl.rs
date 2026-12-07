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
    use webview2_com::{BytesReceivedChangedEventHandler, DownloadStartingEventHandler, StateChangedEventHandler};
    use wry::WebViewExtWindows;

    thread_local! {
        static OPS: RefCell<HashMap<String, ICoreWebView2DownloadOperation>> = RefCell::new(HashMap::new());
        /// web views of closed / renewed tabs, kept (hidden) while a download runs: WebView2 cancels the
        /// downloads of a web view when it is destroyed (they showed as "Cancelled" in Edge's list)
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

    fn bytes(op: &ICoreWebView2DownloadOperation) -> (i64, i64) {
        let (mut got, mut total) = (0i64, 0i64);
        unsafe {
            let _ = op.BytesReceived(&mut got);
            let _ = op.TotalBytesToReceive(&mut total);
        }
        (got, total.max(0))
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn start(args: &ICoreWebView2DownloadStartingEventArgs, op: &ICoreWebView2DownloadOperation, url: &str, suggested: &std::path::Path, path: PathBuf, p: &EventLoopProxy<Ev>, core9: Option<ICoreWebView2_9>) -> windows::core::Result<()> {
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
        let c9 = core9.clone();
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
                    let k = k2.clone();
                    let c9 = c9.clone();
                    glib::timeout_add_local_once(Duration::from_secs(3), move || {
                        if OPS.with(|m| m.borrow().contains_key(&k)) {
                            log(&format!("download still not finished 3 s after the last byte, opening the download list {k}"));
                            if let Some(c9) = &c9 {
                                let _ = c9.SetDefaultDownloadDialogCornerAlignment(COREWEBVIEW2_DEFAULT_DOWNLOAD_DIALOG_CORNER_ALIGNMENT_TOP_RIGHT);
                                let _ = c9.OpenDefaultDownloadDialog();
                            }
                        }
                    });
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
            if op.State(&mut st).is_err() {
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
        let c94 = core9.clone();
        glib::timeout_add_local(Duration::from_millis(500), move || {
            if !OPS.with(|m| m.borrow().contains_key(&k4)) {
                unpark_if_idle();
                return glib::ControlFlow::Break;
            }
            check(&op4);
            // all bytes in but still "in progress": Windows holds the file for a check (an unsigned .exe) and wants
            // the user to answer, so after 3 s show WebView2's own download list where they can Keep it.
            // (BytesReceivedChanged, which also does this, did not fire for downloads saved through the Save dialog.)
            let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
            let _ = op4.State(&mut st);
            let (got, total) = bytes(&op4);
            if st == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS && total > 0 && got >= total {
                let now = now_ms();
                if held_since.get() == 0 {
                    held_since.set(now);
                } else if now - held_since.get() >= 3000 && !asked_poll.get() {
                    asked_poll.set(true);
                    log(&format!("download held 3 s after the last byte, opening the download list {k4}"));
                    if let Some(c9) = &c94 {
                        let _ = c9.SetDefaultDownloadDialogCornerAlignment(COREWEBVIEW2_DEFAULT_DOWNLOAD_DIALOG_CORNER_ALIGNMENT_TOP_RIGHT);
                        let _ = c9.OpenDefaultDownloadDialog();
                    }
                }
            } else {
                held_since.set(0);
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
            let handler = DownloadStartingEventHandler::create(Box::new(move |_, args| {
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
                let (ask, set_dir) = crate::with_br(|br| (s_bool(&br.settings, "downloads.askWhere", false), s_str(&br.settings, "downloads.directory"))).unwrap_or((false, String::new()));
                let dir = if set_dir.is_empty() { downloads_dir() } else { set_dir };
                let _ = std::fs::create_dir_all(&dir);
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
pub fn action(_path: &str, _what: &str) -> bool {
    false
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
