//! Live page translation (same script as the GTK4 build, assets/translate.js): the script runs on every web
//! page, sends the page's text here in batches (ipc channel `tr:msg`), we fetch the translations from Google's
//! public endpoint on a thread and hand them back; the script puts them in place and keeps up with new text.
//! Choices (target language, always / never translate a language) are in `translate.json`. With no target
//! saved, the script uses the browser's language.

use super::*;
use serde_json::{json, Value};
use std::sync::mpsc;
use std::time::Duration;

pub const JS: &str = include_str!("../../assets/translate.js");

fn prefs_path(b: &B) -> PathBuf {
    b.borrow().data.join("translate.json")
}

/// {target, always: [lang], never: [lang]}
fn prefs(b: &B) -> Value {
    let mut p: Value = std::fs::read_to_string(prefs_path(b)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}));
    for k in ["always", "never"] {
        if !p[k].is_array() {
            p[k] = json!([]);
        }
    }
    p
}

fn run(b: &B, tab: u32, js: &str) {
    let v = b.borrow().tabs.iter().find(|t| t.id == tab).and_then(|t| t.view.clone());
    if let Some(v) = v {
        v.run_js(js);
    }
}

/// tr:msg from the page script: {t:"hello"|"pref"|"tr", ...}
pub fn message(b: &B, tab: u32, m: &Value) {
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
