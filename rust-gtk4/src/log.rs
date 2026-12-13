//! `mbrowser.log` in the profile folder (Main menu > More tools > Open log file), like the Windows build's.
//! Everything the browser and WebKit print to the terminal (page console messages, GTK/WebKit warnings, our own
//! messages) is copied into it with the time in front, so a problem can be looked at without starting the
//! browser from a terminal. Crashes are written there too. Kept under 2 MB (the older part moves to mbrowser.old.log).
//!
//! The terminal still gets the same output: fd 1 and 2 become pipes that a thread copies to both places.
//! Programs we start ourselves get the real terminal back (`cmd`), so they do not write into a pipe that goes
//! away when the browser quits (that would kill a text editor opened from here).

use gtk::glib;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, RawFd};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX: u64 = 2_000_000;

struct Log {
    path: PathBuf,
    file: Option<File>,
    written: u64,
}

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();
/// The terminal the browser was started with (stdout, stderr), kept close-on-exec.
static ORIG: OnceLock<(File, File)> = OnceLock::new();

pub fn path() -> PathBuf {
    LOG.get().map(|l| l.lock().unwrap().path.clone()).unwrap_or_else(|| crate::extra::profile_dir(&crate::extra::profile_id()).join("mbrowser.log"))
}

fn stamp() -> String {
    glib::DateTime::now_local().ok().and_then(|d| d.format("%Y-%m-%d %H:%M:%S").ok()).map(|s| s.to_string()).unwrap_or_default()
}

fn open(path: &PathBuf) -> (Option<File>, u64) {
    let mut size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size > MAX {
        let _ = std::fs::rename(path, path.with_extension("old.log"));
        size = 0;
    }
    (std::fs::OpenOptions::new().create(true).append(true).open(path).ok(), size)
}

/// Write lines to the log file only (each gets the time in front).
fn to_file(text: &str) {
    let Some(l) = LOG.get() else { return };
    let mut l = l.lock().unwrap();
    if l.written > MAX {
        l.file = None;
        let (f, n) = open(&l.path);
        l.file = f;
        l.written = n;
    }
    let t = stamp();
    let mut out = String::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        out.push_str(&t);
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    if let Some(f) = l.file.as_mut() {
        if f.write_all(out.as_bytes()).is_ok() {
            l.written += out.len() as u64;
        }
    }
}

/// A line in the log (and on the terminal).
pub fn log(msg: &str) {
    to_file(msg);
    if let Some((_, e)) = ORIG.get() {
        let _ = (&*e).write_all(format!("mbrowser: {msg}\n").as_bytes());
    } else {
        eprintln!("mbrowser: {msg}");
    }
}

/// Start the log for this profile: header line, crash hook, copy of stdout/stderr.
pub fn init(dir: &std::path::Path) {
    let path = dir.join("mbrowser.log");
    let (file, written) = open(&path);
    let _ = LOG.set(Mutex::new(Log { path, file, written }));
    std::panic::set_hook(Box::new(|info| {
        let bt = std::backtrace::Backtrace::force_capture();
        log(&format!("CRASH {info}\n{bt}"));
    }));
    if std::env::var_os("MB_NO_LOG_TEE").is_none() {
        tee();
    }
}

fn dup_cloexec(fd: RawFd) -> Option<File> {
    let n = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    (n >= 0).then(|| unsafe { File::from_raw_fd(n) })
}

fn tee() {
    let (Some(o), Some(e)) = (dup_cloexec(1), dup_cloexec(2)) else { return };
    let _ = ORIG.set((o, e));
    for (fd, which) in [(1, 0), (2, 1)] {
        let mut p = [0 as RawFd; 2];
        if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            continue;
        }
        // the write end becomes fd 1 / 2 (dup2 leaves the copy inheritable, so WebKit's processes write there too)
        if unsafe { libc::dup2(p[1], fd) } < 0 {
            unsafe {
                libc::close(p[0]);
                libc::close(p[1]);
            }
            continue;
        }
        unsafe { libc::close(p[1]) };
        let mut rd = unsafe { File::from_raw_fd(p[0]) };
        let _ = std::thread::Builder::new().name(format!("log-tee{fd}")).spawn(move || {
            let term = ORIG.get().map(|t| if which == 0 { &t.0 } else { &t.1 });
            let mut buf = [0u8; 8192];
            let mut pending = Vec::new();
            loop {
                let n = match rd.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                if let Some(mut t) = term {
                    let _ = t.write_all(&buf[..n]);
                }
                pending.extend_from_slice(&buf[..n]);
                // whole lines go to the file; a very long line without an end goes anyway
                if let Some(end) = pending.iter().rposition(|&c| c == b'\n') {
                    let rest = pending.split_off(end + 1);
                    to_file(&String::from_utf8_lossy(&pending));
                    pending = rest;
                } else if pending.len() > 16_384 {
                    to_file(&String::from_utf8_lossy(&pending));
                    pending.clear();
                }
            }
        });
    }
    // Rust's own stdout is line-buffered over the pipe, so println! lines arrive whole
}

/// A command whose output goes to the real terminal, not into the log pipe (which closes when we quit).
pub fn cmd(program: impl AsRef<OsStr>) -> std::process::Command {
    let mut c = std::process::Command::new(program);
    if let Some((o, e)) = ORIG.get() {
        if let (Ok(o), Ok(e)) = (o.try_clone(), e.try_clone()) {
            c.stdout(o).stderr(e);
        }
    }
    c
}

/// Main menu > More tools > Open log file.
pub fn open_in_editor() {
    log("log opened from the menu");
    let p = path();
    let _ = cmd("xdg-open").arg(&p).spawn();
}
