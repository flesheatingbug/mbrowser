//! Live page translation: assets/translate.js runs in its own script world (`mbtr`) on every web page, finds the
//! text, and sends it here in batches; we fetch the translations from Google's public endpoint on a thread and
//! hand them back, and the script puts them in place (links keep working, new text is translated as it
//! appears). Choices (target language, always / never translate a language) are in `translate.json`.

use super::*;
use serde_json::{json, Value};
use std::sync::mpsc;
use std::time::Duration;
use webkit6::prelude::*;
use webkit6::{UserContentInjectedFrames, UserContentManager, UserScript, UserScriptInjectionTime};

const WORLD: &str = "mbtr";
const JS: &str = include_str!("../../assets/translate.js");

pub fn attach(hook: &Hook, owner: u32, ucm: &UserContentManager) {
    ucm.add_script(&UserScript::for_world(JS, UserContentInjectedFrames::TopFrame, UserScriptInjectionTime::End, WORLD, &[], &[]));
    ucm.register_script_message_handler(WORLD, Some(WORLD));
    let hook = hook.clone();
    ucm.connect_script_message_received(Some(WORLD), move |_, v| {
        let text = v.to_str().to_string();
        if let Some(b) = hook.borrow().clone() {
            glib::idle_add_local_once(move || message(&b, owner, &text));
        }
    });
}

fn prefs_path(b: &B) -> PathBuf {
    b.borrow().data.join("translate.json")
}

/// {target, always: [lang], never: [lang]}
fn prefs(b: &B) -> Value {
    let mut p: Value = std::fs::read_to_string(prefs_path(b)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}));
    if !p["target"].is_string() {
        p["target"] = json!(system_lang());
    }
    for k in ["always", "never"] {
        if !p[k].is_array() {
            p[k] = json!([]);
        }
    }
    p
}

/// The desktop's language (LANG=de_DE.UTF-8 -> de), English when unknown.
pub fn system_lang() -> String {
    let l = std::env::var("LANGUAGE").ok().filter(|s| !s.is_empty()).or_else(|| std::env::var("LANG").ok()).unwrap_or_default();
    let l: String = l.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    if l.len() == 2 && l != "C" { l.to_lowercase() } else { "en".into() }
}

fn run(b: &B, tab: u32, js: &str) {
    if let Some(v) = tab_view(b, tab) {
        v.evaluate_javascript(js, Some(WORLD), None, None::<&gio::Cancellable>, |_| {});
    }
}

fn message(b: &B, tab: u32, text: &str) {
    let Ok(m) = serde_json::from_str::<Value>(text) else { return };
    match m["t"].as_str().unwrap_or("") {
        "hello" => {
            let p = prefs(b);
            run(b, tab, &format!("window.__mbTr&&window.__mbTr.cfg({p})"));
        }
        "pref" => {
            let mut p = prefs(b);
            if let Some(t) = m["target"].as_str() {
                p["target"] = json!(t);
            }
            for (key, list, add) in [("always", "always", true), ("unalways", "always", false), ("never", "never", true)] {
                if let Some(l) = m[key].as_str().filter(|l| !l.is_empty()) {
                    let arr = p[list].as_array_mut().unwrap();
                    arr.retain(|x| x != l);
                    if add {
                        arr.push(json!(l));
                    }
                }
            }
            let _ = std::fs::write(prefs_path(b), serde_json::to_string_pretty(&p).unwrap_or_default());
        }
        "tr" => {
            let id = m["id"].as_u64().unwrap_or(0);
            let tl = m["tl"].as_str().unwrap_or("en").to_string();
            let q: Vec<String> = m["q"].as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
            let (tx, rx) = mpsc::channel::<(Value, String)>();
            std::thread::spawn(move || {
                let r = fetch(&q, &tl);
                let _ = tx.send(match r {
                    Ok((out, lang)) => (json!(out), lang),
                    Err(e) => {
                        eprintln!("translate: {e}");
                        (Value::Null, String::new())
                    }
                });
            });
            let b = b.clone();
            glib::timeout_add_local(Duration::from_millis(40), move || match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(_) => glib::ControlFlow::Break,
                Ok((out, lang)) => {
                    run(&b, tab, &format!("window.__mbTr&&window.__mbTr.got({id},{out},{})", json!(lang)));
                    glib::ControlFlow::Break
                }
            });
        }
        _ => {}
    }
}

/// Translate HTML snippets (`<a i=N>` marks the page's own elements) into `tl`; returns them and the detected
/// language of the first one.
pub fn fetch(q: &[String], tl: &str) -> Result<(Vec<String>, String), String> {
    if q.is_empty() {
        return Ok((vec![], String::new()));
    }
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build();
    // MB_TRANSLATE_URL: a stand-in server for tests
    let base = std::env::var("MB_TRANSLATE_URL").unwrap_or_else(|_| "https://translate.googleapis.com/translate_a/t".into());
    let url = format!("{base}?client=gtx&sl=auto&tl={}&format=html", pct(tl));
    let mut form: Vec<(&str, &str)> = q.iter().map(|s| ("q", s.as_str())).collect();
    form.push(("dt", "t"));
    let mut last = String::new();
    for attempt in 0..2 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(700));
        }
        match agent.post(&url).send_form(&form) {
            Ok(r) => {
                let v: Value = serde_json::from_reader(r.into_reader()).map_err(|e| e.to_string())?;
                return Ok(parse(&v, q.len()));
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

/// One snippet comes back as "text" or ["text","lang"]; several as a list of those.
fn parse(v: &Value, n: usize) -> (Vec<String>, String) {
    let one = |x: &Value| -> (String, String) {
        match x {
            Value::String(s) => (s.clone(), String::new()),
            Value::Array(a) => (a.first().and_then(|s| s.as_str()).unwrap_or("").to_string(), a.get(1).and_then(|s| s.as_str()).unwrap_or("").to_string()),
            _ => (String::new(), String::new()),
        }
    };
    let items: Vec<(String, String)> = match v {
        Value::Array(a) if n == 1 && a.len() == 2 && a[0].is_string() && a[1].is_string() => vec![one(v)],
        Value::Array(a) => a.iter().map(one).collect(),
        Value::String(_) => vec![one(v)],
        _ => vec![],
    };
    let lang = items.iter().map(|x| x.1.clone()).find(|l| !l.is_empty()).unwrap_or_default();
    (items.into_iter().map(|x| x.0).collect(), lang)
}

/// Menu > Translate page: translate the active tab, or show the original again.
pub fn toggle(b: &B) {
    let id = b.borrow().active;
    run(b, id, "window.__mbTr&&window.__mbTr.toggle()");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_shapes() {
        assert_eq!(parse(&json!(["Hello", "de"]), 1), (vec!["Hello".to_string()], "de".to_string()));
        assert_eq!(parse(&json!([["Hello", "de"], ["World", "de"]]), 2).0, vec!["Hello", "World"]);
        assert_eq!(parse(&json!(["Hello", "World"]), 2).0, vec!["Hello", "World"]);
        assert_eq!(parse(&json!("Hello"), 1).0, vec!["Hello"]);
    }
    #[test]
    #[ignore]
    fn live() {
        let (out, lang) = fetch(&["Klicken Sie <a i=0>hier</a>".into(), "Hallo Welt".into()], "en").unwrap();
        assert_eq!(lang, "de");
        assert!(out[0].contains("<a i=0>"));
    }
}
