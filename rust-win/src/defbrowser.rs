//! "Make default browser" (Settings > General).
//!
//! Windows 10/11 never let a program make itself the default: the user picks it in Settings > Default apps.
//! For mbrowser to be listed there it must be registered (ProgID + Capabilities + RegisteredApplications).
//! The installer writes those keys, but the zip build and an install that moved never had them, so the
//! button now writes them itself (per user, HKCU, pointing at the running exe) and then opens Default apps.
//! The work runs on its own thread: the shell may pump window messages while it opens Settings, and doing
//! that inside our event loop is what re-entered tao before (see NESTED in main.rs).

use serde_json::{json, Value};

pub const PROGID: &str = "mbrowserURL";

#[cfg(windows)]
mod win {
    use super::PROGID;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn set(key: &str, name: &str, value: &str) -> bool {
        let (k, n, v) = (w(key), w(name), w(value));
        let name_p = if name.is_empty() { PCWSTR::null() } else { PCWSTR(n.as_ptr()) };
        let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), name_p, REG_SZ.0, Some(v.as_ptr() as *const _), (v.len() * 2) as u32) };
        r.is_ok()
    }

    pub fn get(key: &str, name: &str) -> Option<String> {
        let (k, n) = (w(key), w(name));
        let mut buf = vec![0u16; 512];
        let mut len = (buf.len() * 2) as u32;
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), PCWSTR(n.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)) };
        if r.is_err() {
            return None;
        }
        let n = (len as usize / 2).saturating_sub(1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]))
    }

    /// The same keys as installer/mbrowser.iss, for the exe that is running now.
    pub fn register() -> bool {
        let Ok(exe) = std::env::current_exe() else { return false };
        let exe = exe.to_string_lossy().to_string();
        let icon = format!("{exe},0");
        let cls = format!("Software\\Classes\\{PROGID}");
        let smi = "Software\\Clients\\StartMenuInternet\\mbrowser";
        let caps = format!("{smi}\\Capabilities");
        let mut ok = true;
        ok &= set(&cls, "", "mbrowser Web Page");
        ok &= set(&cls, "URL Protocol", "");
        ok &= set(&format!("{cls}\\DefaultIcon"), "", &icon);
        ok &= set(&format!("{cls}\\shell\\open\\command"), "", &format!("\"{exe}\" \"%1\""));
        ok &= set(smi, "", "mbrowser");
        ok &= set(&format!("{smi}\\DefaultIcon"), "", &icon);
        ok &= set(&format!("{smi}\\shell\\open\\command"), "", &format!("\"{exe}\""));
        ok &= set(&caps, "ApplicationName", "mbrowser");
        ok &= set(&caps, "ApplicationDescription", "A browser that syncs to your own server");
        ok &= set(&caps, "ApplicationIcon", &icon);
        for scheme in ["http", "https"] {
            ok &= set(&format!("{caps}\\URLAssociations"), scheme, PROGID);
        }
        for ext in [".html", ".htm"] {
            ok &= set(&format!("{caps}\\FileAssociations"), ext, PROGID);
        }
        ok &= set("Software\\RegisteredApplications", "mbrowser", &caps);
        // tell Explorer the associations changed, so Default apps lists us without a sign-out
        unsafe { windows::Win32::UI::Shell::SHChangeNotify(windows::Win32::UI::Shell::SHCNE_ASSOCCHANGED, windows::Win32::UI::Shell::SHCNF_IDLIST, None, None) };
        ok
    }

    pub fn open_settings() {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
        // Windows 11 opens mbrowser's own page; Windows 10 ignores the part after ? and shows Default apps
        let target = w("ms-settings:defaultapps?registeredAppUser=mbrowser");
        let verb = w("open");
        let r = unsafe { ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(target.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
        if r.0 as isize <= 32 {
            let plain = w("ms-settings:defaultapps");
            unsafe { ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(plain.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
        }
    }
}

/// True when the user picked mbrowser for both http and https in Default apps.
pub fn is_default() -> bool {
    #[cfg(windows)]
    {
        ["http", "https"].iter().all(|s| {
            win::get(&format!("Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\{s}\\UserChoice"), "ProgId").as_deref() == Some(PROGID)
        })
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("xdg-settings")
            .args(["get", "default-web-browser"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "mbrowser.desktop")
            .unwrap_or(false)
    }
}

pub fn status() -> Value {
    json!({"supported": true, "isDefault": is_default()})
}

/// Register (Windows) and open the system's default-apps page. Returns at once; the work runs on a thread.
pub fn set() -> Value {
    std::thread::spawn(|| {
        #[cfg(windows)]
        {
            let ok = win::register();
            crate::dl::log(&format!("default browser: registered {} ({}), opening Default apps", if ok { "ok" } else { "with errors" }, std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()));
            win::open_settings();
        }
        #[cfg(not(windows))]
        {
            let _ = std::process::Command::new("xdg-settings").args(["set", "default-web-browser", "mbrowser.desktop"]).status();
        }
    });
    json!({"ok": true})
}
