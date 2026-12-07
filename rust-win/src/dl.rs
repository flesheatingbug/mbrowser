//! Downloads on Windows, straight on WebView2's DownloadStarting (wry's handler only reports start and end).
//! We set the file path, hide Edge's own download bubble, report bytes as they arrive, resume a download that
//! was interrupted when WebView2 says it can be resumed, and keep the operation so Pause / Resume / Cancel work.

use super::*;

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
    }

    fn bytes(op: &ICoreWebView2DownloadOperation) -> (i64, i64) {
        let (mut got, mut total) = (0i64, 0i64);
        unsafe {
            let _ = op.BytesReceived(&mut got);
            let _ = op.TotalBytesToReceive(&mut total);
        }
        (got, total.max(0))
    }

    pub fn attach(v: &wry::WebView, proxy: &EventLoopProxy<Ev>) {
        unsafe {
            let Ok(core) = v.controller().CoreWebView2() else { return };
            let Ok(core4) = windows::core::Interface::cast::<ICoreWebView2_4>(&core) else { return };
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
                let dir = downloads_dir();
                let _ = std::fs::create_dir_all(&dir);
                let path = unique_path(&dir, &name);
                let key = path.to_string_lossy().to_string();
                args.SetResultFilePath(&windows::core::HSTRING::from(key.as_str()))?;
                args.SetHandled(true)?;
                OPS.with(|m| m.borrow_mut().insert(key.clone(), op.clone()));
                let _ = p.send_event(Ev::DlStart { url: url.clone(), path: path.clone() });

                // progress, at most every 250 ms
                let p2 = p.clone();
                let k2 = key.clone();
                let last = std::cell::Cell::new(0u64);
                let mut tok = 0i64;
                let _ = op.add_BytesReceivedChanged(
                    &BytesReceivedChangedEventHandler::create(Box::new(move |op, _| {
                        let Some(op) = op else { return Ok(()) };
                        let now = now_ms();
                        if now - last.get() >= 250 {
                            last.set(now);
                            let (got, total) = bytes(&op);
                            let _ = p2.send_event(Ev::DlProgress { path: k2.clone(), received: got, total, state: "progressing".into() });
                        }
                        Ok(())
                    })),
                    &mut tok,
                );

                // the end, or an interruption: resume where WebView2 allows it (a few times), else report it
                let p3 = p.clone();
                let k3 = key.clone();
                let tries = std::cell::Cell::new(0u32);
                let mut tok2 = 0i64;
                let _ = op.add_StateChanged(
                    &StateChangedEventHandler::create(Box::new(move |op, _| {
                        let Some(op) = op else { return Ok(()) };
                        let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
                        op.State(&mut st)?;
                        let (got, total) = bytes(&op);
                        if st == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED {
                            OPS.with(|m| m.borrow_mut().remove(&k3));
                            let _ = p3.send_event(Ev::DlProgress { path: k3.clone(), received: got, total: total.max(got), state: "completed".into() });
                        } else if st == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED {
                            let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
                            let _ = op.InterruptReason(&mut reason);
                            let paused_by_user = reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED;
                            let canceled = reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED;
                            let mut can = windows::core::BOOL::default();
                            let _ = op.CanResume(&mut can);
                            if paused_by_user {
                                let _ = p3.send_event(Ev::DlProgress { path: k3.clone(), received: got, total, state: "paused".into() });
                            } else if !canceled && can.as_bool() && tries.get() < 5 {
                                tries.set(tries.get() + 1);
                                let _ = op.Resume();
                            } else {
                                OPS.with(|m| m.borrow_mut().remove(&k3));
                                let state = if canceled { "cancelled".to_string() } else { format!("interrupted:{}", reason.0) };
                                let _ = p3.send_event(Ev::DlProgress { path: k3.clone(), received: got, total, state });
                            }
                        } else {
                            let _ = p3.send_event(Ev::DlProgress { path: k3.clone(), received: got, total, state: "progressing".into() });
                        }
                        Ok(())
                    })),
                    &mut tok2,
                );
                Ok(())
            }));
            let mut tok = 0i64;
            let _ = core4.add_DownloadStarting(&handler, &mut tok);
        }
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
pub use imp::{action, attach};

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
            x["error"] = json!(format!("Interrupted (reason {r})"));
        }
    }
    push(b);
    let _ = changed_state;
}
