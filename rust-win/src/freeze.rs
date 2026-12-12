//! Freeze reports. A thread outside the event loop asks it for a heartbeat every 2 s; when none comes for 8 s,
//! mbrowser.log gets a "FREEZE" line naming the last thing the loop was doing, and on Windows a small minidump
//! (`freeze-<time>.dmp` beside the log) with every thread's stack, readable with mbrowser_win.pdb.
//! A crash leaves its own CRASH line; a freeze left nothing before this.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static BEAT: AtomicU64 = AtomicU64::new(0);
static DOING: Mutex<String> = Mutex::new(String::new());

/// The event loop is alive (called at the top of each pass).
pub fn beat() {
    BEAT.store(now_ms(), Ordering::Relaxed);
}

/// What the loop is about to do, for the report.
pub fn doing(what: impl Into<String>) {
    if let Ok(mut d) = DOING.lock() {
        *d = what.into();
    }
}

pub fn start(proxy: EventLoopProxy<Ev>) {
    beat();
    std::thread::spawn(move || {
        let mut reported_at = 0u64;
        loop {
            std::thread::sleep(Duration::from_millis(2000));
            if proxy.send_event(Ev::Tick).is_err() {
                break;
            }
            let last = BEAT.load(Ordering::Relaxed);
            let stuck = now_ms().saturating_sub(last);
            if stuck >= 8000 && reported_at != last {
                reported_at = last;
                let what = DOING.lock().map(|d| d.clone()).unwrap_or_default();
                let dump = write_dump();
                dl::log(&format!("FREEZE: the window has not responded for {} s; last: {what}{}", stuck / 1000, dump.map(|p| format!("; dump {}", p.display())).unwrap_or_default()));
            } else if reported_at != 0 && reported_at != last && stuck < 8000 {
                dl::log(&format!("FREEZE over after {} s", (last.saturating_sub(reported_at)) / 1000));
                reported_at = 0;
            }
        }
    });
}

#[cfg(windows)]
fn write_dump() -> Option<PathBuf> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Diagnostics::Debug::{MiniDumpWithThreadInfo, MiniDumpWithUnloadedModules, MiniDumpWriteDump, MINIDUMP_TYPE};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};
    let dir = data_dir();
    // keep the newest 3
    let mut old: Vec<PathBuf> = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("freeze-") && n.ends_with(".dmp"))).collect();
    old.sort();
    while old.len() >= 3 {
        let _ = std::fs::remove_file(old.remove(0));
    }
    let path = dir.join(format!("freeze-{}.dmp", now_ms() / 1000));
    let f = std::fs::File::create(&path).ok()?;
    let ok = unsafe {
        MiniDumpWriteDump(GetCurrentProcess(), GetCurrentProcessId(), HANDLE(f.as_raw_handle()), MINIDUMP_TYPE(MiniDumpWithThreadInfo.0 | MiniDumpWithUnloadedModules.0), None, None, None).is_ok()
    };
    if ok { Some(path) } else { None }
}

#[cfg(not(windows))]
fn write_dump() -> Option<PathBuf> {
    None
}
