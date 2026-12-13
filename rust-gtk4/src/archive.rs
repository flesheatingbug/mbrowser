//! "Add to zip archive" on a finished download: packs the file into `<name>.zip` next to it on a worker
//! thread. The archive shows up in the downloads list as its own entry (progress while it is written,
//! then a normal finished file that can be opened, shown or removed). Same file in both Rust ports.

use super::*;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

struct Job {
    id: u64,
    stop: Arc<AtomicBool>,
}

thread_local! {
    static JOBS: RefCell<Vec<Job>> = const { RefCell::new(Vec::new()) };
}

/// A free name next to `src`: `report.pdf` -> `report.zip`, then `report (2).zip`, ...
pub fn target_for(src: &Path) -> PathBuf {
    let dir = src.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "archive".into());
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{stem}.zip") } else { format!("{stem} ({n}).zip") };
        let p = dir.join(&name);
        let part = dir.join(format!("{name}.part"));
        if !p.exists() && !part.exists() {
            return p;
        }
        n += 1;
    }
}

/// Zip time stamp from a file time (UTC; zip has no time zone).
fn zip_time(t: std::time::SystemTime) -> zip::DateTime {
    let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // days since 1970-01-01 -> civil date (Howard Hinnant's algorithm)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    zip::DateTime::from_date_and_time(y.clamp(1980, 2107) as u16, m as u8, d as u8, (rem / 3600) as u8, (rem % 3600 / 60) as u8, (rem % 60) as u8).unwrap_or_default()
}

/// Write `src` into a new zip at `dest`. `done` counts the bytes read; `stop` cancels (the part file is removed).
pub fn make_zip(src: &Path, dest: &Path, done: &AtomicU64, stop: &AtomicBool) -> Result<(), String> {
    let meta = std::fs::metadata(src).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Not a file".into());
    }
    let name = src.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let part = PathBuf::from(format!("{}.part", dest.to_string_lossy()));
    let run = || -> Result<(), String> {
        let out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut zw = zip::ZipWriter::new(std::io::BufWriter::new(out));
        let mut opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(meta.len() >= 0xFFFF_0000);
        if let Ok(t) = meta.modified() {
            opts = opts.last_modified_time(zip_time(t));
        }
        zw.start_file(name.as_str(), opts).map_err(|e| e.to_string())?;
        let mut f = std::fs::File::open(src).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            zw.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            done.fetch_add(n as u64, Ordering::Relaxed);
        }
        let mut inner = zw.finish().map_err(|e| e.to_string())?;
        inner.flush().map_err(|e| e.to_string())?;
        drop(inner);
        std::fs::rename(&part, dest).map_err(|e| e.to_string())
    };
    let r = run();
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

/// Start zipping the finished download `id`. Returns false when it is not a finished file.
pub fn start(b: &B, id: u64) -> bool {
    let src = b.borrow().downloads.iter().find(|d| d["id"].as_u64() == Some(id) && d["state"] == "completed").and_then(|d| d["path"].as_str().map(PathBuf::from));
    let Some(src) = src.filter(|p| p.is_file()) else { return false };
    let dest = target_for(&src);
    let total = std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
    let name = dest.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let nid = {
        let mut br = b.borrow_mut();
        br.dl_next += 1;
        let nid = br.dl_next;
        br.downloads.push(json!({"id": nid, "name": name, "url": "", "total": total, "received": 0, "state": "progressing",
            "path": dest.to_string_lossy(), "started": now_ms(), "archive": true}));
        nid
    };
    push(b);
    let (done, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
    JOBS.with(|j| j.borrow_mut().push(Job { id: nid, stop: stop.clone() }));
    let result: Arc<Mutex<Option<Result<(), String>>>> = Arc::new(Mutex::new(None));
    {
        let (done, stop, result) = (done.clone(), stop.clone(), result.clone());
        std::thread::spawn(move || {
            let r = make_zip(&src, &dest, &done, &stop);
            *result.lock().unwrap() = Some(r);
        });
    }
    let b = b.clone();
    glib::timeout_add_local(Duration::from_millis(250), move || {
        let fin = result.lock().unwrap().take();
        let got = done.load(Ordering::Relaxed);
        {
            let mut br = b.borrow_mut();
            if let Some(x) = br.downloads.iter_mut().find(|d| d["id"].as_u64() == Some(nid)) {
                x["received"] = json!(got);
                match &fin {
                    Some(Ok(())) => {
                        x["state"] = json!("completed");
                        let size = x["path"].as_str().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
                        x["total"] = json!(size);
                        x["received"] = json!(size);
                    }
                    Some(Err(e)) if e == "Cancelled" => x["state"] = json!("cancelled"),
                    Some(Err(e)) => {
                        x["state"] = json!("interrupted");
                        x["error"] = json!(format!("Couldn't make the archive: {e}"));
                    }
                    None => {}
                }
            }
        }
        push(&b);
        if fin.is_some() {
            JOBS.with(|j| j.borrow_mut().retain(|j| j.id != nid));
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
    true
}

/// Cancel an archive that is being written. Returns false when `id` is not one.
pub fn cancel(id: u64) -> bool {
    JOBS.with(|j| {
        j.borrow().iter().find(|j| j.id == id).map(|j| j.stop.store(true, Ordering::Relaxed)).is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zips_a_file() {
        let dir = std::env::temp_dir().join(format!("mbzip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("hello.txt");
        let data: Vec<u8> = (0..300_000u32).flat_map(|i| (i % 251).to_le_bytes()).collect();
        std::fs::write(&src, &data).unwrap();
        let dest = target_for(&src);
        assert_eq!(dest, dir.join("hello.zip"));
        let (done, stop) = (AtomicU64::new(0), AtomicBool::new(false));
        make_zip(&src, &dest, &done, &stop).unwrap();
        assert_eq!(done.load(Ordering::Relaxed), data.len() as u64);
        assert_eq!(target_for(&src), dir.join("hello (2).zip"));
        let mut z = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
        let mut e = z.by_name("hello.txt").unwrap();
        let mut back = vec![];
        e.read_to_end(&mut back).unwrap();
        assert_eq!(back, data);
        // a cancelled run leaves nothing behind
        stop.store(true, Ordering::Relaxed);
        let d2 = target_for(&src);
        assert!(make_zip(&src, &d2, &done, &stop).is_err());
        assert!(!d2.exists() && !PathBuf::from(format!("{}.part", d2.to_string_lossy())).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
