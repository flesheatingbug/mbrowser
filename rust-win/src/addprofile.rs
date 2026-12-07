//! "Add a profile" (my://addprofile): an existing profile from the connected server, a new profile on
//! it, a profile from another server, or a local one. Same channels and answers as main.js.

use super::*;

fn answer(b: &B, src: &str, id: u64, v: Value) {
    if let Some(view) = view_for(b, src) {
        view.run_js(&format!("window.__res({id},{v});"));
    }
}

fn conn(b: &B) -> (String, String, Value, String) {
    let br = b.borrow();
    let st = &br.settings;
    (s_str(st, "sync.server"), s_str(st, "sync.token"), st["sync"]["account"].clone(), sync::device_name(st))
}

fn taken() -> Vec<String> {
    extra::load_profiles()["profiles"].as_array().map(|a| a.iter().filter_map(|p| p["name"].as_str().map(|n| n.to_lowercase())).collect()).unwrap_or_default()
}

fn unique_name(n: &str) -> String {
    let t = taken();
    let mut name = n.to_string();
    let mut i = 2;
    while t.contains(&name.to_lowercase()) {
        name = format!("{n} {i}");
        i += 1;
    }
    name
}

/// Create a profile on this computer, optionally signed in to a server profile already.
fn make_profile(b: &B, name: &str, color: &Value, avatar: &Value, sync: Option<Value>, open: bool) -> Value {
    let r = extra::profiles_invoke(b, "profiles:create", &[json!({"name": name, "color": color, "avatar": avatar})]).unwrap_or(json!({}));
    let Some(id) = r["id"].as_str().map(String::from) else { return r };
    if let Some(sy) = sync {
        let dir = extra::profile_dir(&id);
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("settings.json");
        let mut cur = read_json(&f).filter(|v| v.is_object()).unwrap_or(json!({}));
        if !cur["sync"].is_object() {
            cur["sync"] = json!({});
        }
        for (k, v) in sy.as_object().cloned().unwrap_or_default() {
            cur["sync"][k] = v;
        }
        // holds the sync token
        homenet::write_private(&f, &serde_json::to_string_pretty(&cur).unwrap_or_default());
    }
    if open {
        extra::spawn_self(&[format!("--profile={id}")], None);
    }
    r
}

/// Adding a profile hands it access to the account, so the account password (and code) is asked again.
fn confirm(server: &str, account: &Value, o: &Value) -> Value {
    let Some(user) = account["user"].as_str().filter(|u| !u.is_empty()) else { return json!({"ok": true}) };
    let url = format!("{}/api/auth/device-login", server.trim_end_matches('/'));
    let body = json!({"username": user, "password": o["password"].as_str().unwrap_or(""), "totp": o["totp"].as_str().unwrap_or(""), "list": true});
    let (code, text) = match sync::agent().post(&url).set("content-type", "application/json").send_string(&body.to_string()) {
        Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(c, r)) => (c, r.into_string().unwrap_or_default()),
        Err(e) => return json!({"error": format!("Cannot reach the server: {e}")}),
    };
    if code == 404 {
        return json!({"ok": true});
    }
    let d: Value = serde_json::from_str(&text).unwrap_or(json!({}));
    if !(200..300).contains(&code) {
        return json!({"error": d["error"].as_str().map(String::from).unwrap_or(format!("Sign-in failed (HTTP {code})")), "needTotp": d["needTotp"].as_bool().unwrap_or(false)});
    }
    json!({"ok": true})
}

pub fn invoke(b: &B, ch: &str, a: &[Value]) -> Option<Value> {
    Some(match ch {
        "addprofile:info" => {
            let (server, token, acc, _) = conn(b);
            let ready = !server.is_empty() && !token.is_empty();
            let user = acc["user"].as_str().unwrap_or("").to_string();
            json!({"connected": ready, "server": server, "user": user, "profile": acc["profile"].as_str().unwrap_or(""), "hasAccount": ready && !user.is_empty()})
        }
        "addprofile:local" => {
            let o = a.get(0).cloned().unwrap_or(json!({}));
            let name = o["name"].as_str().unwrap_or("").trim().to_string();
            make_profile(b, &name, &o["color"], &o["avatar"], None, o["open"].as_bool().unwrap_or(false))
        }
        _ => return None,
    })
}

pub fn async_invoke(b: &B, ch: &str, a: &[Value], src: &str, id: u64) -> bool {
    if !matches!(ch, "addprofile:serverProfiles" | "addprofile:verify" | "addprofile:useConnected" | "addprofile:newServer") {
        return false;
    }
    let o = a.get(0).cloned().unwrap_or(json!({}));
    let (server, token, acc, device) = conn(b);
    let ready = !server.is_empty() && !token.is_empty();
    let srcs = src.to_string();
    let not_connected = json!({"error": "This profile is not connected to a server."});
    match ch {
        "addprofile:serverProfiles" => {
            if !ready {
                answer(b, src, id, not_connected);
                return true;
            }
            let have = taken();
            sync::job(b, srcs, id, move || match sync::call(&server, &token, "GET", "/api/profiles", None, false) {
                Ok(r) => {
                    let list: Vec<Value> = r["profiles"].as_array().cloned().unwrap_or_default().iter().map(|p| {
                        let name = p["name"].as_str().unwrap_or("").to_string();
                        json!({"id": p["id"], "name": name, "color": p["color"].as_str().unwrap_or(""), "avatar": p["avatar"].as_str().unwrap_or(""),
                               "current": p["current"].as_bool().unwrap_or(false), "here": have.contains(&name.to_lowercase())})
                    }).collect();
                    json!({"profiles": list})
                }
                Err(e) => json!({"error": format!("Cannot reach the server: {e}")}),
            }, |_, _| {});
        }
        "addprofile:verify" => {
            sync::job(b, srcs, id, move || confirm(&server, &acc, &o), |_, _| {});
        }
        "addprofile:useConnected" => {
            if !ready {
                answer(b, src, id, not_connected);
                return true;
            }
            let b2 = b.clone();
            let open = o["open"].as_bool().unwrap_or(false);
            vault::fetch_then(b, move || {
                let c = confirm(&server, &acc, &o);
                if !c["ok"].as_bool().unwrap_or(false) {
                    return Ok(json!({"answer": c}));
                }
                let (pid, name) = if let Some(n) = o["newName"].as_str() {
                    let n = n.trim();
                    if n.is_empty() {
                        return Ok(json!({"answer": {"error": "Enter a name for the new profile."}}));
                    }
                    let c = sync::call(&server, &token, "POST", "/api/profiles", Some(&json!({"name": n})), false)?;
                    (c["id"].clone(), c["name"].as_str().unwrap_or(n).to_string())
                } else {
                    let list = sync::call(&server, &token, "GET", "/api/profiles", None, false)?;
                    let Some(p) = list["profiles"].as_array().and_then(|l| l.iter().find(|p| p["id"] == o["id"]).cloned()) else {
                        return Ok(json!({"answer": {"error": "That profile is no longer on the server."}}));
                    };
                    (p["id"].clone(), p["name"].as_str().unwrap_or("Profile").to_string())
                };
                let sw = sync::call(&server, &token, "POST", "/api/switch", Some(&json!({"profile": pid, "device": device})), false)?;
                let pname = sw["profile"]["name"].as_str().map(String::from).unwrap_or(name.clone());
                Ok(json!({"name": name, "sync": {"server": server, "token": sw["token"], "account": {"user": acc["user"].as_str().unwrap_or(""), "profile": pname}}}))
            }, move |r| {
                let v = match r {
                    Err(e) => json!({"error": e}),
                    Ok(r) if r.get("answer").is_some() => r["answer"].clone(),
                    Ok(r) => make_profile(&b2, &unique_name(r["name"].as_str().unwrap_or("Profile")), &json!(""), &json!(""), Some(r["sync"].clone()), open),
                };
                answer(&b2, &srcs, id, v);
            });
        }
        _ => {
            // addprofile:newServer: step 1 lists the server's profiles, step 2 signs in to one (or creates it)
            let base = o["server"].as_str().unwrap_or("").trim().trim_end_matches('/').to_string();
            if !(base.starts_with("http://") || base.starts_with("https://")) {
                answer(b, src, id, json!({"error": "Enter the server address, starting with http:// or https://."}));
                return true;
            }
            let mut req = o.clone();
            let has_profile = o["profile"].as_str().is_some_and(|s| !s.is_empty());
            req["list"] = json!(!has_profile);
            req["create"] = json!(o["create"].as_bool().unwrap_or(false));
            let user = o["username"].as_str().unwrap_or("").to_string();
            let b2 = b.clone();
            vault::fetch_then(b, move || Ok(sync::login(&base, &device, &req).as_object().cloned().map(|mut m| { m.insert("_base".into(), json!(base)); Value::Object(m) }).unwrap_or(json!({}))), move |r| {
                let r = r.unwrap_or_else(|e| json!({"error": e}));
                let v = if let Some(t) = r["token"].as_str() {
                    let pname = r["profile"]["name"].as_str().map(String::from).or_else(|| o["profile"].as_str().map(String::from)).unwrap_or("Profile".into());
                    let sy = json!({"server": r["_base"], "token": t, "account": {"user": user, "profile": pname}});
                    make_profile(&b2, &unique_name(&pname), &json!(""), &json!(""), Some(sy), o["open"].as_bool().unwrap_or(false))
                } else {
                    let mut r = r;
                    if let Some(m) = r.as_object_mut() { m.remove("_base"); }
                    r
                };
                answer(&b2, &srcs, id, v);
            });
        }
    }
    true
}
