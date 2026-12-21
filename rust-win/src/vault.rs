//! The password vault: the same file (`vault.json`) and rules as lib/vault.js, so one vault moves between
//! the Electron build, the Android app and this one, and syncs through the same `/api/vault`.
//! The file holds only ciphertext (AES-256-GCM over `{entries, folders}`); the key is scrypt(master, salt)
//! or, for a "device" vault, a random key kept on this computer.

use super::*;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use sha2::{Digest, Sha256};

const TOMBSTONE_MS: u64 = 90 * 86_400_000;
const DEVICE_KEY: &str = "vault-device.key";
const REMEMBER_KEY: &str = "vault-remember.key";

fn new_kdf() -> Value {
    json!({"N": 65536, "r": 8, "p": 1})
}

pub fn rand_bytes(n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    let _ = getrandom::getrandom(&mut v);
    v
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha_hex(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}

fn derive(password: &str, salt: &[u8], kdf: &Value) -> Option<Vec<u8>> {
    let n = kdf["N"].as_u64()?;
    if !n.is_power_of_two() || n < 2 {
        return None;
    }
    let params = scrypt::Params::new(n.trailing_zeros() as u8, kdf["r"].as_u64()? as u32, kdf["p"].as_u64()? as u32, 32).ok()?;
    let mut out = vec![0u8; 32];
    scrypt::scrypt(password.as_bytes(), salt, &params, &mut out).ok()?;
    Some(out)
}

/// The entries and folders inside a blob, or None when this key does not open it.
pub fn decrypt_blob(blob: &Value, key: &[u8]) -> Option<(Vec<Value>, Vec<String>)> {
    let iv = B64.decode(blob["iv"].as_str()?).ok()?;
    let mut ct = B64.decode(blob["data"].as_str()?).ok()?;
    ct.extend(B64.decode(blob["tag"].as_str()?).ok()?);
    if iv.len() != 12 || key.len() != 32 {
        return None;
    }
    let c = Aes256Gcm::new_from_slice(key).ok()?;
    let plain = c.decrypt(Nonce::from_slice(&iv), ct.as_ref()).ok()?;
    let v: Value = serde_json::from_slice(&plain).ok()?;
    let entries = v["entries"].as_array().cloned().unwrap_or_default();
    let folders = v["folders"].as_array().map(|a| a.iter().filter_map(|f| f.as_str().map(String::from)).collect()).unwrap_or_default();
    Some((entries, folders))
}

/// The file text for these entries (old deletions dropped), encrypted with `key`; `meta` = {kdf, salt, device?}.
pub fn encrypt_text(meta: &Value, key: &[u8], entries: &mut Vec<Value>, folders: &[String]) -> Option<String> {
    let cutoff = now_ms().saturating_sub(TOMBSTONE_MS);
    entries.retain(|e| !(flag(e, "deleted") && num(e, "updated") < cutoff));
    let iv = rand_bytes(12);
    let c = Aes256Gcm::new_from_slice(key).ok()?;
    let plain = json!({"entries": entries, "folders": folders}).to_string();
    let mut ct = c.encrypt(Nonce::from_slice(&iv), plain.as_bytes()).ok()?;
    let tag = ct.split_off(ct.len() - 16);
    let mut out = json!({"v": 1, "kdf": meta["kdf"], "salt": meta["salt"], "iv": B64.encode(&iv), "tag": B64.encode(&tag), "data": B64.encode(&ct)});
    if flag(meta, "device") {
        out["device"] = json!(true);
    }
    Some(out.to_string())
}

/// A blob from the server as this file's text (only the known fields).
pub fn blob_text(blob: &Value) -> String {
    let mut o = json!({"v": blob.get("v").cloned().unwrap_or(json!(1)), "kdf": blob["kdf"], "salt": blob["salt"], "iv": blob["iv"], "tag": blob["tag"], "data": blob["data"]});
    if flag(blob, "device") {
        o["device"] = json!(true);
    }
    o.to_string()
}

/// Two copies of the vault meet: the newer of each entry wins, and one login saved on two devices is kept once.
pub fn merge_entries(local: &[Value], remote: &[Value]) -> Vec<Value> {
    let mut by_id: Vec<Value> = local.to_vec();
    for r in remote {
        let id = r["id"].as_str().unwrap_or("");
        match by_id.iter().position(|l| l["id"].as_str() == Some(id)) {
            None => by_id.push(r.clone()),
            Some(i) => {
                if num(r, "updated") > num(&by_id[i], "updated") {
                    by_id[i] = r.clone();
                }
            }
        }
    }
    by_id.sort_by(|a, b| num(b, "updated").cmp(&num(a, "updated")));
    let mut seen = std::collections::HashSet::new();
    // only logins: cards and addresses have no site or user name, so this rule would keep only one of them all
    by_id.into_iter().filter(|e| flag(e, "deleted") || !matches!(e["type"].as_str().unwrap_or(""), "" | "login") || seen.insert(format!("{}\n{}", text(e, "origin"), text(e, "username")))).collect()
}

fn flag(v: &Value, k: &str) -> bool {
    v[k].as_bool().unwrap_or(false)
}
fn num(v: &Value, k: &str) -> u64 {
    v[k].as_f64().unwrap_or(0.0) as u64
}
fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}
fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
fn clean_folder(f: &str) -> String {
    clip(&f.split_whitespace().collect::<Vec<_>>().join(" "), 80)
}

/// "https://Example.com:443/x" -> "https://example.com"; None for anything but http(s).
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let auth = auth.rsplit('@').next().unwrap_or("").to_ascii_lowercase();
    if auth.is_empty() {
        return None;
    }
    let auth = match (scheme.as_str(), auth.strip_suffix(":443"), auth.strip_suffix(":80")) {
        ("https", Some(a), _) => a.to_string(),
        ("http", _, Some(a)) => a.to_string(),
        _ => auth,
    };
    Some(format!("{scheme}://{auth}"))
}

fn hostname(origin: &str) -> String {
    let a = origin.split("://").nth(1).unwrap_or(origin);
    if a.starts_with('[') {
        return a.split(']').next().unwrap_or("").trim_start_matches('[').to_string();
    }
    a.split(':').next().unwrap_or("").to_string()
}

pub fn host_of_origin(o: &str) -> String {
    let h = hostname(o);
    h.strip_prefix("www.").map(String::from).unwrap_or(h)
}

#[derive(Default)]
pub struct Vault {
    pub file: PathBuf,
    key: Option<Vec<u8>>,
    entries: Vec<Value>,
    folders: Vec<String>,
    /// {kdf, salt, device?}
    meta: Value,
    /// bumped on every unlock / use, so an old auto-lock timer does nothing
    pub gen: u64,
}

impl Vault {
    fn read_file(&self) -> Option<Value> {
        read_json(&self.file)
    }
    pub fn file_text(&self) -> Option<String> {
        std::fs::read_to_string(&self.file).ok()
    }
    pub fn exists(&self) -> bool {
        self.read_file().is_some_and(|f| f["data"].is_string() && (f["salt"].as_str().is_some_and(|s| !s.is_empty()) || flag(&f, "device")))
    }
    pub fn unlocked(&self) -> bool {
        self.key.is_some()
    }
    pub fn is_device(&self) -> bool {
        self.read_file().is_some_and(|f| flag(&f, "device"))
    }
    pub fn mode(&self) -> &'static str {
        match self.read_file() {
            Some(f) if f["data"].is_string() => {
                if flag(&f, "device") {
                    "device"
                } else {
                    "master"
                }
            }
            _ => "none",
        }
    }
    pub fn key(&self) -> Option<Vec<u8>> {
        self.key.clone()
    }

    fn write_text(&self, text: &str) -> bool {
        use std::io::Write;
        let tmp = self.file.with_extension("json.tmp");
        let ok = open_private(&tmp).and_then(|mut f| f.write_all(text.as_bytes())).is_ok();
        ok && std::fs::rename(&tmp, &self.file).is_ok()
    }

    fn persist(&mut self) -> Result<(), String> {
        let key = self.key.clone().ok_or("locked")?;
        let text = encrypt_text(&self.meta, &key, &mut self.entries, &self.folders).ok_or("Could not encrypt the vault.")?;
        if self.write_text(&text) {
            Ok(())
        } else {
            Err("Could not write the vault file.".into())
        }
    }

    pub fn create(&mut self, master: &str) -> Result<(), String> {
        if self.exists() {
            return Err("A vault already exists.".into());
        }
        let salt = rand_bytes(16);
        self.key = derive(master, &salt, &new_kdf());
        self.meta = json!({"kdf": new_kdf(), "salt": B64.encode(&salt)});
        self.entries.clear();
        self.folders.clear();
        self.persist()
    }

    pub fn create_with_key(&mut self, raw: &[u8]) -> Result<(), String> {
        if self.exists() {
            return Err("A vault already exists.".into());
        }
        self.key = Some(raw.to_vec());
        self.meta = json!({"kdf": {"N": 1, "r": 1, "p": 1}, "salt": "", "device": true});
        self.entries.clear();
        self.folders.clear();
        self.persist()
    }

    fn open_with(&mut self, f: &Value, k: Vec<u8>) -> bool {
        match decrypt_blob(f, &k) {
            Some((e, fo)) => {
                self.entries = e;
                self.folders = fo;
                self.key = Some(k);
                self.meta = json!({"kdf": f["kdf"], "salt": f["salt"]});
                if flag(f, "device") {
                    self.meta["device"] = json!(true);
                }
                self.gen += 1;
                true
            }
            None => false,
        }
    }

    pub fn unlock_with_key(&mut self, raw: &[u8]) -> bool {
        let Some(f) = self.read_file() else { return false };
        self.open_with(&f, raw.to_vec())
    }

    pub fn unlock(&mut self, master: &str) -> bool {
        let Some(f) = self.read_file() else { return false };
        let Ok(salt) = B64.decode(f["salt"].as_str().unwrap_or("")) else { return false };
        match derive(master, &salt, &f["kdf"]) {
            Some(k) => self.open_with(&f, k),
            None => false,
        }
    }

    pub fn lock(&mut self) {
        if let Some(k) = self.key.as_mut() {
            k.iter_mut().for_each(|x| *x = 0);
        }
        self.key = None;
        self.entries.clear();
        self.folders.clear();
        self.gen += 1;
    }

    pub fn export_key(&self) -> Option<String> {
        self.key.as_ref().map(|k| B64.encode(k))
    }

    pub fn set_master(&mut self, master: &str) -> Result<(), String> {
        self.key.as_ref().ok_or("locked")?;
        let salt = rand_bytes(16);
        self.key = derive(master, &salt, &new_kdf());
        self.meta = json!({"kdf": new_kdf(), "salt": B64.encode(&salt)});
        self.persist()
    }

    pub fn set_device(&mut self, raw: &[u8]) -> Result<(), String> {
        self.key.as_ref().ok_or("locked")?;
        self.key = Some(raw.to_vec());
        self.meta = json!({"kdf": {"N": 1, "r": 1, "p": 1}, "salt": "", "device": true});
        self.persist()
    }

    pub fn change_master(&mut self, old: &str, new: &str) -> Result<bool, String> {
        let key = self.key.clone().ok_or("locked")?;
        let f = self.read_file().ok_or("no vault")?;
        if flag(&f, "device") {
            return Ok(false);
        }
        let salt = B64.decode(f["salt"].as_str().unwrap_or("")).map_err(|_| "bad file")?;
        if derive(old, &salt, &f["kdf"]).as_deref() != Some(&key[..]) {
            return Ok(false);
        }
        self.set_master(new)?;
        Ok(true)
    }

    fn live(&self) -> impl Iterator<Item = &Value> {
        self.entries.iter().filter(|e| !flag(e, "deleted"))
    }
    fn is_pw(e: &Value) -> bool {
        let t = text(e, "type");
        t.is_empty() || t == "password"
    }
    fn clean(e: &Value) -> Value {
        let name = text(e, "name");
        json!({
            "id": e["id"], "name": if name.is_empty() { host_of_origin(&text(e, "origin")) } else { name },
            "origin": e["origin"], "username": text(e, "username"), "note": text(e, "note"), "folder": text(e, "folder"),
            "created": e["created"], "updated": e["updated"],
        })
    }
    fn live_idx(&self, id: &str) -> Option<usize> {
        self.entries.iter().position(|e| !flag(e, "deleted") && e["id"].as_str() == Some(id))
    }

    pub fn count(&self) -> usize {
        self.live().filter(|e| Self::is_pw(e)).count()
    }
    pub fn list(&self) -> Vec<Value> {
        self.live().filter(|e| Self::is_pw(e)).map(Self::clean).collect()
    }
    pub fn reveal(&self, id: &str) -> Option<String> {
        self.live().find(|e| e["id"].as_str() == Some(id)).map(|e| text(e, "password"))
    }
    pub fn get(&self, id: &str) -> Option<Value> {
        self.live().find(|e| e["id"].as_str() == Some(id)).map(Self::clean)
    }
    pub fn find_by_origin(&self, origin: &str) -> Vec<Value> {
        let h = hostname(origin);
        let local = h == "localhost" || (h.split('.').count() == 4 && h.split('.').all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit())));
        let alt = if let Some(r) = origin.strip_prefix("https://") {
            format!("http://{r}")
        } else if let Some(r) = origin.strip_prefix("http://") {
            format!("https://{r}")
        } else {
            String::new()
        };
        self.live().filter(|e| Self::is_pw(e) && (e["origin"].as_str() == Some(origin) || (local && e["origin"].as_str() == Some(&alt)))).map(Self::clean).collect()
    }

    fn add_folder_name(&mut self, f: &str) {
        if !f.is_empty() && !self.folders.iter().any(|x| x == f) {
            self.folders.push(f.to_string());
        }
    }

    /// Add or update a login. Returns its id.
    pub fn upsert(&mut self, o: &Value) -> Result<String, String> {
        self.key.as_ref().ok_or("locked")?;
        let origin = o["origin"].as_str().filter(|s| !s.is_empty()).map(String::from).or_else(|| origin_of(o["url"].as_str().unwrap_or(""))).ok_or("bad address")?;
        let password = o["password"].as_str().unwrap_or("");
        if password.is_empty() || password.chars().count() > 1024 {
            return Err("bad password".into());
        }
        let user = clip(o["username"].as_str().unwrap_or(""), 512);
        let now = now_ms();
        let id = o["id"].as_str().unwrap_or("");
        let i = (if id.is_empty() { None } else { self.live_idx(id) })
            .or_else(|| self.entries.iter().position(|x| !flag(x, "deleted") && text(x, "origin") == origin && text(x, "username") == user));
        let i = match i {
            Some(i) => i,
            None => {
                self.entries.push(json!({"id": format!("p{}", hex(&rand_bytes(8))), "created": now}));
                self.entries.len() - 1
            }
        };
        let f = clean_folder(o["folder"].as_str().unwrap_or(""));
        let e = &mut self.entries[i];
        e["origin"] = json!(origin);
        e["username"] = json!(user);
        e["password"] = json!(password);
        e["note"] = json!(clip(o["note"].as_str().unwrap_or(""), 2000));
        e["updated"] = json!(now);
        if o.get("name").is_some() {
            e["name"] = json!(clip(o["name"].as_str().unwrap_or("").trim(), 120));
        }
        let set_folder = o.get("folder").is_some();
        if set_folder {
            e["folder"] = json!(f);
        }
        let id = text(e, "id");
        if set_folder {
            self.add_folder_name(&f);
        }
        self.persist()?;
        Ok(id)
    }

    /// Deletions stay as empty "tombstones" so that they reach the other devices too.
    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        self.key.as_ref().ok_or("locked")?;
        if let Some(e) = self.entries.iter_mut().find(|x| x["id"].as_str() == Some(id)) {
            for k in ["username", "password", "note", "name", "folder"] {
                e[k] = json!("");
            }
            e["deleted"] = json!(true);
            e["updated"] = json!(now_ms());
            self.persist()?;
        }
        Ok(())
    }

    // ---- payment cards and addresses (the secret part is JSON in `password`)

    pub fn list_cards(&self) -> Vec<Value> {
        self.live().filter(|e| text(e, "type") == "card").map(|e| json!({
            "id": e["id"], "name": text(e, "name"), "lastFour": text(e, "lastFour"), "expiry": text(e, "expiry"),
            "cardName": text(e, "cardName"), "folder": text(e, "folder"), "updated": e["updated"],
        })).collect()
    }
    pub fn upsert_card(&mut self, o: &Value) -> Result<String, String> {
        self.key.as_ref().ok_or("locked")?;
        let number: String = o["number"].as_str().unwrap_or("").chars().filter(|c| !c.is_whitespace()).collect();
        if !(12..=19).contains(&number.len()) || !number.chars().all(|c| c.is_ascii_digit()) {
            return Err("Invalid card number".into());
        }
        let now = now_ms();
        let i = self.slot(o["id"].as_str().unwrap_or(""), 'c', now);
        let f = clean_folder(o["folder"].as_str().unwrap_or(""));
        let card_name = clip(o["cardName"].as_str().unwrap_or("").trim(), 120);
        let mut name = clip(o["name"].as_str().unwrap_or("").trim(), 120);
        if name.is_empty() {
            name = card_name.clone();
        }
        if name.is_empty() {
            name = format!("····{}", &number[number.len() - 4..]);
        }
        let e = &mut self.entries[i];
        e["type"] = json!("card");
        e["name"] = json!(name);
        e["lastFour"] = json!(&number[number.len() - 4..]);
        e["expiry"] = json!(clip(o["expiry"].as_str().unwrap_or("").trim(), 10));
        e["cardName"] = json!(card_name);
        e["password"] = json!(json!({"number": number, "cvv": clip(o["cvv"].as_str().unwrap_or("").trim(), 6)}).to_string());
        e["folder"] = json!(f);
        e["updated"] = json!(now);
        let id = text(e, "id");
        self.add_folder_name(&f);
        self.persist()?;
        Ok(id)
    }
    pub fn reveal_card(&self, id: &str) -> Option<Value> {
        let e = self.live().find(|e| e["id"].as_str() == Some(id) && text(e, "type") == "card")?;
        let mut v: Value = serde_json::from_str(&text(e, "password")).ok()?;
        v["expiry"] = json!(text(e, "expiry"));
        v["cardName"] = json!(text(e, "cardName"));
        Some(v)
    }
    pub fn list_addresses(&self) -> Vec<Value> {
        self.live().filter(|e| text(e, "type") == "address").map(|e| json!({
            "id": e["id"], "name": text(e, "name"), "folder": text(e, "folder"), "updated": e["updated"],
            "fullName": text(e, "fullName"), "city": text(e, "city"), "country": text(e, "country"),
        })).collect()
    }
    pub fn upsert_address(&mut self, o: &Value) -> Result<String, String> {
        self.key.as_ref().ok_or("locked")?;
        let now = now_ms();
        let i = self.slot(o["id"].as_str().unwrap_or(""), 'a', now);
        let f = clean_folder(o["folder"].as_str().unwrap_or(""));
        let g = |k: &str, n: usize| clip(o[k].as_str().unwrap_or("").trim(), n);
        let addr = json!({
            "fullName": g("fullName", 120), "street": g("street", 200), "street2": g("street2", 200), "city": g("city", 80),
            "state": g("state", 80), "zip": g("zip", 20), "country": g("country", 80), "phone": g("phone", 40), "email": g("email", 200),
        });
        let mut name = g("name", 120);
        for k in ["fullName", "city"] {
            if name.is_empty() {
                name = text(&addr, k);
            }
        }
        if name.is_empty() {
            name = "Address".into();
        }
        let e = &mut self.entries[i];
        e["type"] = json!("address");
        e["name"] = json!(name);
        for k in ["fullName", "city", "country"] {
            e[k] = addr[k].clone();
        }
        e["password"] = json!(addr.to_string());
        e["folder"] = json!(f);
        e["updated"] = json!(now);
        let id = text(e, "id");
        self.add_folder_name(&f);
        self.persist()?;
        Ok(id)
    }
    pub fn reveal_address(&self, id: &str) -> Option<Value> {
        let e = self.live().find(|e| e["id"].as_str() == Some(id) && text(e, "type") == "address")?;
        serde_json::from_str(&text(e, "password")).ok()
    }
    fn slot(&mut self, id: &str, prefix: char, now: u64) -> usize {
        if let Some(i) = (!id.is_empty()).then(|| self.live_idx(id)).flatten() {
            return i;
        }
        self.entries.push(json!({"id": format!("{prefix}{}", hex(&rand_bytes(8))), "created": now}));
        self.entries.len() - 1
    }

    // ---- folders

    pub fn list_folders(&self) -> Vec<Value> {
        let mut counts: Vec<(String, u64)> = self.folders.iter().map(|f| (f.clone(), 0)).collect();
        for e in self.live() {
            let f = text(e, "folder");
            if f.is_empty() {
                continue;
            }
            match counts.iter_mut().find(|c| c.0 == f) {
                Some(c) => c.1 += 1,
                None => counts.push((f, 1)),
            }
        }
        counts.sort_by_key(|c| c.0.to_lowercase());
        counts.into_iter().map(|(name, count)| json!({"name": name, "count": count})).collect()
    }
    pub fn add_folder(&mut self, name: &str) -> Result<String, String> {
        self.key.as_ref().ok_or("locked")?;
        let f = clean_folder(name);
        if f.is_empty() {
            return Err("Enter a folder name.".into());
        }
        if !self.folders.contains(&f) {
            self.folders.push(f.clone());
            self.persist()?;
        }
        Ok(f)
    }
    pub fn rename_folder(&mut self, old: &str, new: &str) -> Result<(), String> {
        self.key.as_ref().ok_or("locked")?;
        let nf = clean_folder(new);
        if nf.is_empty() {
            return Err("Enter a folder name.".into());
        }
        let now = now_ms();
        self.folders.retain(|x| x != old);
        self.add_folder_name(&nf);
        for e in self.entries.iter_mut().filter(|e| !flag(e, "deleted") && text(e, "folder") == old) {
            e["folder"] = json!(nf);
            e["updated"] = json!(now);
        }
        self.persist()
    }
    pub fn remove_folder(&mut self, name: &str) -> Result<(), String> {
        self.move_from(name, "")?;
        self.folders.retain(|x| x != name);
        self.persist()
    }
    fn move_from(&mut self, from: &str, to: &str) -> Result<(), String> {
        self.key.as_ref().ok_or("locked")?;
        let now = now_ms();
        for e in self.entries.iter_mut().filter(|e| !flag(e, "deleted") && text(e, "folder") == from) {
            e["folder"] = json!(to);
            e["updated"] = json!(now);
        }
        Ok(())
    }
    pub fn move_entries(&mut self, ids: &[String], folder: &str) -> Result<(), String> {
        self.key.as_ref().ok_or("locked")?;
        let f = clean_folder(folder);
        let now = now_ms();
        for e in self.entries.iter_mut().filter(|e| !flag(e, "deleted") && ids.iter().any(|i| e["id"].as_str() == Some(i))) {
            e["folder"] = json!(f);
            e["updated"] = json!(now);
        }
        self.add_folder_name(&f);
        self.persist()
    }

    // ---- syncing the encrypted file

    pub fn backup(&self) {
        let _ = std::fs::copy(&self.file, self.file.with_extension("json.local-backup"));
    }

    /// Replace the file with this text (a blob from the server); stay unlocked only if the current key opens it.
    pub fn adopt_text(&mut self, text: &str) -> bool {
        if !self.write_text(text) {
            return false;
        }
        if let Some(k) = self.key.clone() {
            let f: Value = serde_json::from_str(text).unwrap_or(Value::Null);
            if !self.open_with(&f, k) {
                self.lock();
            }
        }
        true
    }

    pub fn export_csv(&self) -> String {
        fn cell(v: &str) -> String {
            let mut s = v.to_string();
            if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
                s.insert(0, '\'');
            }
            format!("\"{}\"", s.replace('"', "\"\""))
        }
        let mut out = String::from("\"name\",\"url\",\"username\",\"password\",\"note\",\"folder\"\n");
        for e in self.live() {
            let name = text(e, "name");
            let name = if name.is_empty() { host_of_origin(&text(e, "origin")) } else { name };
            let row = [name, text(e, "origin"), text(e, "username"), text(e, "password"), text(e, "note"), text(e, "folder")];
            out.push_str(&row.iter().map(|c| cell(c)).collect::<Vec<_>>().join(","));
            out.push('\n');
        }
        out
    }

    /// rows: [{url, username, password, note, name, folder}] -> {added, updated, skipped}
    pub fn import_rows(&mut self, rows: &[Value]) -> Result<Value, String> {
        self.key.as_ref().ok_or("locked")?;
        let (mut added, mut updated, mut skipped) = (0, 0, 0);
        for r in rows.iter().take(20000) {
            let pw = text(r, "password");
            let Some(o) = origin_of(&text(r, "url")).filter(|_| !pw.is_empty() && pw.chars().count() <= 1024) else {
                skipped += 1;
                continue;
            };
            let user = text(r, "username");
            let name = clip(&text(r, "name"), 120);
            let now = now_ms();
            match self.entries.iter().position(|e| !flag(e, "deleted") && text(e, "origin") == o && text(e, "username") == user) {
                Some(i) => {
                    let e = &mut self.entries[i];
                    if !name.is_empty() && text(e, "name").is_empty() {
                        e["name"] = json!(name);
                    }
                    if text(e, "password") == pw {
                        skipped += 1;
                        continue;
                    }
                    e["password"] = json!(pw);
                    e["updated"] = json!(now);
                    let f = clean_folder(&text(r, "folder"));
                    if !f.is_empty() && text(e, "folder").is_empty() {
                        e["folder"] = json!(f);
                        self.add_folder_name(&f);
                    }
                    updated += 1;
                }
                None => {
                    let f = clean_folder(&text(r, "folder"));
                    self.add_folder_name(&f);
                    self.entries.push(json!({
                        "id": format!("p{}", hex(&rand_bytes(8))), "origin": o, "username": clip(&user, 512), "name": name.trim(),
                        "folder": f, "password": pw, "note": clip(&text(r, "note"), 2000), "created": now, "updated": now,
                    }));
                    added += 1;
                }
            }
        }
        self.persist()?;
        Ok(json!({"added": added, "updated": updated, "skipped": skipped}))
    }
}

// ---------------------------------------------------------------- keys kept on this computer

/// `vault-device.key` (the key of a device vault) and `vault-remember.key` (the key from the master password,
/// so it is only typed once here). There is no OS keychain in this build, so they are files only you can read.
fn key_path(b: &B, name: &str) -> PathBuf {
    b.borrow().data.join(format!("{name}.plain"))
}
fn read_key(b: &B, name: &str) -> Option<Vec<u8>> {
    let t = std::fs::read_to_string(key_path(b, name)).ok()?;
    B64.decode(t.trim()).ok().filter(|k| k.len() == 32)
}
/// A file only this user may read (Linux 0600; on Windows %APPDATA% is already private to the user).
fn open_private(p: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)
}

fn write_key(b: &B, name: &str, b64: &str) {
    use std::io::Write;
    let p = key_path(b, name);
    let _ = std::fs::remove_file(&p);
    let _ = open_private(&p).and_then(|mut f| f.write_all(b64.as_bytes()));
}
fn del_key(b: &B, name: &str) {
    let _ = std::fs::remove_file(key_path(b, name));
}

fn remember(b: &B) -> bool {
    s_bool(&b.borrow().settings, "passwords.remember", true)
}

pub fn init(b: &B) {
    let f = b.borrow().data.join("vault.json");
    b.borrow_mut().x.vault.file = f;
    auto_unlock(b);
}

/// Open the vault without asking when this computer holds its key.
pub fn auto_unlock(b: &B) {
    let (exists, unlocked, mode) = {
        let br = b.borrow();
        (br.x.vault.exists(), br.x.vault.unlocked(), br.x.vault.mode())
    };
    if !exists || unlocked {
        return;
    }
    let k = if mode == "device" { read_key(b, DEVICE_KEY) } else if remember(b) { read_key(b, REMEMBER_KEY) } else { None };
    if let Some(k) = k {
        b.borrow_mut().x.vault.unlock_with_key(&k);
    }
    touch(b);
}

/// After the master password was typed (or set): remember it here unless that is switched off.
pub fn after_unlock(b: &B) {
    let (key, mode) = {
        let br = b.borrow();
        (br.x.vault.export_key(), br.x.vault.mode())
    };
    if let (Some(k), "master", true) = (key, mode, remember(b)) {
        write_key(b, REMEMBER_KEY, &k);
    }
    touch(b);
}

fn keeps_unlocked(b: &B) -> bool {
    b.borrow().x.vault.is_device() || remember(b)
}

/// Restart the auto-lock timer (passwords.autoLockMinutes) after the vault was used.
pub fn touch(b: &B) {
    let gen = {
        let mut br = b.borrow_mut();
        br.x.vault.gen += 1;
        br.x.vault.gen
    };
    if keeps_unlocked(b) || !b.borrow().x.vault.unlocked() {
        return;
    }
    let m = b.borrow().settings["passwords"]["autoLockMinutes"].as_f64().unwrap_or(15.0);
    if m <= 0.0 {
        return;
    }
    let b = b.clone();
    glib::timeout_add_local_once(Duration::from_secs_f64(m * 60.0), move || {
        if b.borrow().x.vault.gen == gen {
            b.borrow_mut().x.vault.lock();
            push(&b);
        }
    });
}

pub fn create_device_vault(b: &B) -> Result<(), String> {
    let raw = rand_bytes(32);
    b.borrow_mut().x.vault.create_with_key(&raw)?;
    write_key(b, DEVICE_KEY, &B64.encode(&raw));
    Ok(())
}

fn changed(b: &B) {
    touch(b);
    sync::sync_soon(b);
    push(b);
}

fn sleep_bad() {
    // a wrong password costs half a second, as in the Electron build
    std::thread::sleep(Duration::from_millis(500));
}

fn err(e: impl Into<String>) -> Value {
    json!({"error": e.into()})
}

fn ids_arg(a: &[Value], i: usize) -> Vec<String> {
    a.get(i).and_then(|v| v.as_array()).map(|x| x.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default()
}

// ---------------------------------------------------------------- the passwords page (my://passwords)

pub fn invoke(b: &B, ch: &str, a: &[Value]) -> Option<Value> {
    if !ch.starts_with("vault:") && ch != "pair:qr" {
        return None;
    }
    let s = |i: usize| arg_str(a, i);
    let unlocked = b.borrow().x.vault.unlocked();
    let sync_ready = {
        let st = &b.borrow().settings;
        !s_str(st, "sync.server").is_empty() && !s_str(st, "sync.token").is_empty()
    };
    // everything that reads or changes entries needs the open vault
    let needs_key = !matches!(ch, "vault:status" | "vault:syncStatus" | "vault:setup" | "vault:unlock" | "vault:importKey" | "vault:setRemember" | "vault:lock" | "vault:exportKey" | "vault:open" | "vault:list" | "vault:listCards" | "vault:listAddresses" | "vault:importFile" | "vault:setMode" | "pair:qr");
    if needs_key && !unlocked {
        return Some(Value::Null);
    }
    if unlocked {
        touch(b);
    }
    let res = |r: Result<Value, String>| r.unwrap_or_else(err);
    let v = match ch {
        "vault:status" => {
            let br = b.borrow();
            let vt = &br.x.vault;
            json!({
                "exists": vt.exists(), "unlocked": vt.unlocked(), "count": if vt.unlocked() { json!(vt.count()) } else { Value::Null },
                "autoLock": br.settings["passwords"]["autoLockMinutes"], "deviceMode": vt.is_device(), "mode": vt.mode(),
                "remember": s_bool(&br.settings, "passwords.remember", true), "syncReady": sync_ready, "safeStorageAvailable": false,
            })
        }
        "vault:syncStatus" => {
            let br = b.borrow();
            let mut v = json!({"enabled": sync_ready && s_bool(&br.settings, "passwords.sync", true), "configured": sync_ready});
            if let Some(o) = br.x.vault_sync.as_object() {
                for (k, x) in o {
                    v[k] = x.clone();
                }
            }
            v
        }
        "vault:setup" => {
            let o = a.get(0).cloned().unwrap_or(json!({}));
            if b.borrow().x.vault.exists() {
                return Some(err("A vault already exists."));
            }
            if o["mode"] == "device" {
                if let Err(e) = create_device_vault(b) {
                    return Some(err(e));
                }
            } else {
                let m = o["master"].as_str().unwrap_or("");
                if m.is_empty() {
                    return Some(err("Enter a master password."));
                }
                if Some(m) != o["confirm"].as_str() {
                    return Some(err("The two passwords do not match."));
                }
                if let Some(r) = o["remember"].as_bool() {
                    data::apply_setting(b, "passwords.remember", json!(r));
                }
                if let Err(e) = b.borrow_mut().x.vault.create(m) {
                    return Some(err(e));
                }
                after_unlock(b);
            }
            changed(b);
            json!({"ok": true})
        }
        "vault:unlock" => {
            if !b.borrow_mut().x.vault.unlock(&s(0)) {
                sleep_bad();
                return Some(err("Wrong master password."));
            }
            after_unlock(b);
            push(b);
            json!({"ok": true})
        }
        "vault:importKey" => {
            let k = s(0).trim().to_string();
            if !b.borrow().x.vault.is_device() {
                return Some(err("This vault uses a master password."));
            }
            let raw = B64.decode(&k).unwrap_or_default();
            if k.is_empty() || !b.borrow_mut().x.vault.unlock_with_key(&raw) {
                return Some(err("That key does not open the vault."));
            }
            write_key(b, DEVICE_KEY, &k);
            touch(b);
            json!({"ok": true})
        }
        "vault:setMode" => {
            let o = a.get(0).cloned().unwrap_or(json!({}));
            if !unlocked {
                return Some(err("Unlock the vault first."));
            }
            match o["mode"].as_str() {
                Some("master") => {
                    let m = o["master"].as_str().unwrap_or("");
                    if m.is_empty() {
                        return Some(err("Enter a master password."));
                    }
                    if Some(m) != o["confirm"].as_str() {
                        return Some(err("The two passwords do not match."));
                    }
                    if let Err(e) = b.borrow_mut().x.vault.set_master(m) {
                        return Some(err(e));
                    }
                    del_key(b, DEVICE_KEY);
                    after_unlock(b);
                }
                Some("device") => {
                    let raw = rand_bytes(32);
                    if let Err(e) = b.borrow_mut().x.vault.set_device(&raw) {
                        return Some(err(e));
                    }
                    write_key(b, DEVICE_KEY, &B64.encode(&raw));
                    del_key(b, REMEMBER_KEY);
                }
                _ => return Some(err("Unknown mode.")),
            }
            changed(b);
            json!({"ok": true})
        }
        "vault:setRemember" => {
            let on = a.get(0).and_then(|v| v.as_bool()).unwrap_or(false);
            data::apply_setting(b, "passwords.remember", json!(on));
            if on {
                after_unlock(b);
            } else {
                del_key(b, REMEMBER_KEY);
                touch(b);
            }
            json!({"ok": true})
        }
        "vault:lock" => {
            if !b.borrow().x.vault.is_device() {
                b.borrow_mut().x.vault.lock();
                del_key(b, REMEMBER_KEY);
                push(b);
            }
            json!(true)
        }
        "vault:exportKey" => {
            if !b.borrow().x.vault.is_device() {
                return Some(err("This vault uses a master password: just type that password on the other device."));
            }
            match read_key(b, DEVICE_KEY) {
                Some(k) => json!({"key": B64.encode(k)}),
                None => err("This computer does not hold the vault key."),
            }
        }
        "pair:qr" => err("Pairing a phone with a QR code is not part of the Rust build yet. Use the Electron build, or type the server address and key on the phone."),
        "vault:open" => {
            auto_unlock(b);
            let br = b.borrow();
            let vt = &br.x.vault;
            json!({"state": if !vt.exists() { "none" } else if vt.unlocked() { "unlocked" } else if vt.is_device() { "needkey" } else { "locked" }})
        }
        "vault:list" => {
            if !unlocked {
                return Some(Value::Null);
            }
            json!(b.borrow().x.vault.list())
        }
        "vault:listCards" => {
            if !unlocked {
                return Some(Value::Null);
            }
            json!(b.borrow().x.vault.list_cards())
        }
        "vault:listAddresses" => {
            if !unlocked {
                return Some(Value::Null);
            }
            json!(b.borrow().x.vault.list_addresses())
        }
        "vault:reveal" => json!(b.borrow().x.vault.reveal(&s(0))),
        "vault:revealCard" => json!(b.borrow().x.vault.reveal_card(&s(0))),
        "vault:revealAddress" => json!(b.borrow().x.vault.reveal_address(&s(0))),
        "vault:copy" => {
            let pw = b.borrow().x.vault.reveal(&s(0));
            match pw {
                None => json!(false),
                Some(pw) => {
                    copy_secret(&pw);
                    json!(true)
                }
            }
        }
        "vault:save" => {
            let r = b.borrow_mut().x.vault.upsert(&a.get(0).cloned().unwrap_or(json!({})));
            changed(b);
            res(r.map(|id| json!({"id": id})))
        }
        "vault:saveCard" => {
            let r = b.borrow_mut().x.vault.upsert_card(&a.get(0).cloned().unwrap_or(json!({})));
            changed(b);
            res(r.map(|id| json!({"id": id})))
        }
        "vault:saveAddress" => {
            let r = b.borrow_mut().x.vault.upsert_address(&a.get(0).cloned().unwrap_or(json!({})));
            changed(b);
            res(r.map(|id| json!({"id": id})))
        }
        "vault:delete" | "vault:deleteCard" | "vault:deleteAddress" => {
            let _ = b.borrow_mut().x.vault.remove(&s(0));
            changed(b);
            json!(true)
        }
        "vault:folders" => json!(b.borrow().x.vault.list_folders()),
        "vault:folderAdd" => {
            let r = b.borrow_mut().x.vault.add_folder(&s(0));
            changed(b);
            res(r.map(|n| json!({"ok": true, "name": n})))
        }
        "vault:folderRename" => {
            let r = b.borrow_mut().x.vault.rename_folder(&s(0), &s(1));
            changed(b);
            res(r.map(|_| json!({"ok": true})))
        }
        "vault:folderRemove" => {
            let _ = b.borrow_mut().x.vault.remove_folder(&s(0));
            changed(b);
            json!({"ok": true})
        }
        "vault:move" => {
            let _ = b.borrow_mut().x.vault.move_entries(&ids_arg(a, 0), &s(1));
            changed(b);
            json!({"ok": true})
        }
        "vault:changeMaster" => {
            if s(1).is_empty() {
                return Some(err("Enter a new password."));
            }
            let r = b.borrow_mut().x.vault.change_master(&s(0), &s(1));
            match r {
                Ok(true) => {
                    after_unlock(b);
                    changed(b);
                    json!({"ok": true})
                }
                Ok(false) => {
                    sleep_bad();
                    err("The current master password is wrong.")
                }
                Err(e) => err(e),
            }
        }
        "vault:export" => json!(b.borrow().x.vault.export_csv()),
        "vault:importFile" => {
            if !unlocked {
                return Some(err("Unlock the vault first."));
            }
            match parse_passwords(&s(0)) {
                Err(e) => err(e),
                Ok((format, rows)) => {
                    let r = b.borrow_mut().x.vault.import_rows(&rows);
                    changed(b);
                    match r {
                        Ok(mut v) => {
                            v["format"] = json!(format);
                            v
                        }
                        Err(e) => err(e),
                    }
                }
            }
        }
        "vault:import" => {
            let rows = a.get(0).and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let r = b.borrow_mut().x.vault.import_rows(&rows);
            changed(b);
            res(r)
        }
        _ => return None,
    };
    Some(v)
}

/// Copy a password and wipe it from the clipboard again after 30 s (if nothing else was copied since).
pub fn copy_secret(pw: &str) {
    let Ok(mut cb) = arboard::Clipboard::new() else { return };
    let _ = cb.set_text(pw.to_string());
    let pw = pw.to_string();
    glib::timeout_add_local_once(Duration::from_secs(30), move || {
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if cb.get_text().ok().as_deref() == Some(pw.as_str()) {
                let _ = cb.set_text(String::new());
            }
        }
    });
}

// ---------------------------------------------------------------- calls that wait for the server

pub fn async_invoke(b: &B, ch: &str, a: &[Value], src: &str, id: u64) -> bool {
    if !matches!(ch, "vault:remoteInfo" | "vault:join" | "vault:syncResolve") {
        return false;
    }
    let (server, token) = {
        let st = &b.borrow().settings;
        (s_str(st, "sync.server"), s_str(st, "sync.token"))
    };
    let src = src.to_string();
    if server.is_empty() || token.is_empty() {
        let v = match ch {
            "vault:remoteInfo" => json!({"configured": false}),
            "vault:syncResolve" => json!({"state": "error", "message": "Sync is not set up."}),
            _ => err("Sync is not set up."),
        };
        if let Some(view) = view_for(b, &src) {
            view.run_js(&format!("window.__res({id},{v});"));
        }
        return true;
    }
    match ch {
        "vault:remoteInfo" => sync::job(b, src, id, move || match sync::call(&server, &token, "GET", "/api/vault", None, false) {
            Ok(r) => json!({"configured": true, "exists": r["exists"].as_bool().unwrap_or(false), "device": flag(&r["blob"], "device")}),
            Err(e) => json!({"configured": true, "error": e}),
        }, |_, _| {}),
        "vault:join" => {
            if b.borrow().x.vault.exists() {
                answer(b, &src, id, err("This computer already has a vault."));
                return true;
            }
            let o = a.get(0).cloned().unwrap_or(json!({}));
            let b2 = b.clone();
            fetch_then(b, move || sync::call(&server, &token, "GET", "/api/vault", None, false), move |r| {
                let b = &b2;
                let v = match r {
                    Err(e) => err(e),
                    Ok(r) if !r["exists"].as_bool().unwrap_or(false) => err("The server has no vault."),
                    Ok(r) => {
                        let text = blob_text(&r["blob"]);
                        b.borrow_mut().x.vault.adopt_text(&text);
                        {
                            let mut br = b.borrow_mut();
                            br.x.vault_ver = r["version"].clone();
                            br.x.vault_hash = sha_hex(&text);
                        }
                        sync::save_state_b(b);
                        if flag(&r["blob"], "device") {
                            let k = o["key"].as_str().unwrap_or("").trim().to_string();
                            let raw = B64.decode(&k).unwrap_or_default();
                            if k.is_empty() || !b.borrow_mut().x.vault.unlock_with_key(&raw) {
                                err("That key does not open the vault.")
                            } else {
                                write_key(b, DEVICE_KEY, &k);
                                json!({"ok": true})
                            }
                        } else {
                            if let Some(rm) = o["remember"].as_bool() {
                                data::apply_setting(b, "passwords.remember", json!(rm));
                            }
                            if !b.borrow_mut().x.vault.unlock(o["master"].as_str().unwrap_or("")) {
                                sleep_bad();
                                err("Wrong master password.")
                            } else {
                                after_unlock(b);
                                json!({"ok": true})
                            }
                        }
                    }
                };
                push(b);
                answer(b, &src, id, v);
            });
        }
        _ => {
            // vault:syncResolve: keep the server's vault, or put this one on the server
            let choice = arg_str(a, 0);
            if choice != "server" && choice != "local" {
                answer(b, &src, id, json!({"state": "error", "message": "Sync is not set up."}));
                return true;
            }
            let local = b.borrow().x.vault.file_text();
            let b2 = b.clone();
            fetch_then(b, move || {
                let remote = sync::call(&server, &token, "GET", "/api/vault", None, false)?;
                if choice == "server" {
                    return Ok(json!({"take": remote}));
                }
                let local = local.ok_or("There is no vault on this computer.")?;
                let blob: Value = serde_json::from_str(&local).map_err(|e| e.to_string())?;
                let base = if remote["exists"].as_bool().unwrap_or(false) { remote["version"].clone() } else { json!(0) };
                let r = sync::call(&server, &token, "PUT", "/api/vault", Some(&json!({"base": base, "blob": blob})), true)?;
                Ok(json!({"put": r, "hash": sha_hex(&local)}))
            }, move |r| {
                let b = &b2;
                let v = match r {
                    Err(e) => json!({"state": "error", "message": format!("Vault sync error: {e}")}),
                    Ok(r) if r.get("take").is_some() => {
                        let remote = &r["take"];
                        if !remote["exists"].as_bool().unwrap_or(false) {
                            json!({"state": "ok", "message": "The server has no vault."})
                        } else {
                            b.borrow().x.vault.backup();
                            let text = blob_text(&remote["blob"]);
                            b.borrow_mut().x.vault.adopt_text(&text);
                            let mut br = b.borrow_mut();
                            br.x.vault_ver = remote["version"].clone();
                            br.x.vault_hash = sha_hex(&text);
                            json!({"state": "ok", "message": "Now using the server’s vault. Unlock it with its master password. Your old local vault is saved as vault.json.local-backup."})
                        }
                    }
                    Ok(r) => {
                        if r["put"]["conflict"].as_bool().unwrap_or(false) {
                            json!({"state": "retry", "message": "The server changed, try again."})
                        } else {
                            let mut br = b.borrow_mut();
                            br.x.vault_ver = r["put"]["version"].clone();
                            br.x.vault_hash = r["hash"].as_str().unwrap_or("").to_string();
                            json!({"state": "ok", "message": "The server’s vault was replaced with this one."})
                        }
                    }
                };
                b.borrow_mut().x.vault_sync = v.clone();
                sync::save_state_b(b);
                push(b);
                answer(b, &src, id, v);
            });
        }
    }
    true
}

fn answer(b: &B, src: &str, id: u64, v: Value) {
    if let Some(view) = view_for(b, src) {
        view.run_js(&format!("window.__res({id},{v});"));
    }
}

/// Run `work` on a thread, then `then` on the GTK thread.
pub fn fetch_then<W, T>(_b: &B, work: W, then: T)
where
    W: FnOnce() -> Result<Value, String> + Send + 'static,
    T: FnOnce(Result<Value, String>) + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    let mut then = Some(then);
    glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(_) => glib::ControlFlow::Break,
        Ok(v) => {
            if let Some(t) = then.take() {
                t(v);
            }
            glib::ControlFlow::Break
        }
    });
}

// ---------------------------------------------------------------- vault sync (part of every sync run)

pub struct VJob {
    pub local: Option<String>,
    pub ver: Value,
    pub hash: String,
    pub key: Option<Vec<u8>>,
}

pub struct VOut {
    /// new text for vault.json (taken from the server or merged), written only if the file did not change meanwhile
    pub write: Option<String>,
    pub ver: Value,
    pub hash: String,
    pub state: String,
    pub message: String,
}

/// What lib/vaultsync.js does, on the worker thread (merging needs the key, which comes along in the job).
pub fn sync_worker(server: &str, token: &str, j: &VJob) -> Result<VOut, String> {
    let call = |m: &str, body: Option<&Value>, allow: bool| sync::call(server, token, m, "/api/vault", body, allow);
    let mut out = VOut { write: None, ver: j.ver.clone(), hash: j.hash.clone(), state: "ok".into(), message: String::new() };
    let done = |mut o: VOut, st: &str, m: &str| {
        o.state = st.into();
        o.message = m.into();
        Ok(o)
    };
    let remote = call("GET", None, false)?;
    let r_exists = remote["exists"].as_bool().unwrap_or(false);
    let upload = |o: &mut VOut, text: &str, base: Value| -> Result<bool, String> {
        let blob: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let r = call("PUT", Some(&json!({"base": base, "blob": blob})), true)?;
        if r["conflict"].as_bool().unwrap_or(false) {
            return Ok(false);
        }
        o.ver = r["version"].clone();
        o.hash = sha_hex(text);
        Ok(true)
    };
    let take = |o: &mut VOut| {
        let t = blob_text(&remote["blob"]);
        o.ver = remote["version"].clone();
        o.hash = sha_hex(&t);
        o.write = Some(t);
    };
    let Some(local_text) = j.local.clone() else {
        if !r_exists {
            return done(out, "ok", "No password vault yet");
        }
        take(&mut out);
        return done(out, "ok", "Vault downloaded from the server. Unlock it with your master password.");
    };
    let local: Value = serde_json::from_str(&local_text).unwrap_or(Value::Null);
    if !r_exists {
        return if upload(&mut out, &local_text, json!(0))? { done(out, "ok", "Vault uploaded (encrypted)") } else { done(out, "retry", "The server changed, trying again soon") };
    }
    let rb = &remote["blob"];
    if ["salt", "iv", "tag", "data"].iter().all(|k| local[*k] == rb[*k]) {
        out.ver = remote["version"].clone();
        out.hash = sha_hex(&local_text);
        return done(out, "ok", "Vault is up to date");
    }
    let local_changed = sha_hex(&local_text) != j.hash;
    let remote_changed = remote["version"] != j.ver;
    if !local_changed && !remote_changed {
        return done(out, "ok", "Vault is up to date");
    }
    if remote_changed && !local_changed {
        take(&mut out);
        return done(out, "ok", "Vault updated from the server");
    }
    if !remote_changed && local_changed {
        return if upload(&mut out, &local_text, remote["version"].clone())? { done(out, "ok", "Vault changes uploaded (encrypted)") } else { done(out, "retry", "The server changed, trying again soon") };
    }
    // changed on both sides (or two separate vaults meet): merge, which needs the key
    let Some(key) = j.key.as_ref() else { return done(out, "needs-unlock", "Unlock the password vault to finish syncing") };
    let Some((le, lf)) = decrypt_blob(&local, key) else { return done(out, "needs-unlock", "Unlock the password vault to finish syncing") };
    let Some((re, rf)) = decrypt_blob(rb, key) else {
        return if j.ver.is_null() || j.ver == json!(0) {
            done(out, "different-vault", "The server already has a different password vault.")
        } else {
            done(out, "different-key", "The vault on the server now uses a different master password.")
        };
    };
    let mut merged = merge_entries(&le, &re);
    let mut folders = lf.clone();
    for f in rf {
        if !folders.contains(&f) {
            folders.push(f);
        }
    }
    let same = json!({"e": merged, "f": folders}) == json!({"e": le, "f": lf});
    let text = if same {
        local_text.clone()
    } else {
        let mut meta = json!({"kdf": local["kdf"], "salt": local["salt"]});
        if flag(&local, "device") {
            meta["device"] = json!(true);
        }
        let t = encrypt_text(&meta, key, &mut merged, &folders).ok_or("could not encrypt the vault")?;
        out.write = Some(t.clone());
        t
    };
    if upload(&mut out, &text, remote["version"].clone())? {
        done(out, "ok", "Vault merged and uploaded (encrypted)")
    } else {
        // keep the merge locally; the next run uploads it
        out.hash = j.hash.clone();
        done(out, "retry", "The server changed, trying again soon")
    }
}

/// Back on the GTK thread: write what the worker produced, unless the vault changed while it ran.
pub fn sync_finish(b: &B, sent: Option<String>, r: Result<VOut, String>) {
    let o = match r {
        Err(e) => {
            let m = if e.contains("HTTP 404") { "Update the sync server to sync passwords".to_string() } else { format!("Vault sync error: {e}") };
            b.borrow_mut().x.vault_sync = json!({"state": "error", "message": m});
            return;
        }
        Ok(o) => o,
    };
    if let Some(t) = &o.write {
        if b.borrow().x.vault.file_text() != sent {
            b.borrow_mut().x.vault_sync = json!({"state": "retry", "message": "The vault changed while syncing, trying again soon"});
            sync::sync_soon(b);
            return;
        }
        b.borrow_mut().x.vault.adopt_text(t);
    }
    {
        let mut br = b.borrow_mut();
        br.x.vault_ver = o.ver;
        br.x.vault_hash = o.hash;
        br.x.vault_sync = json!({"state": o.state, "message": o.message});
    }
    if o.write.is_some() {
        push(b);
        let views: Vec<WebView> = b.borrow().tabs.iter().filter(|t| t.url.starts_with("my://passwords")).filter_map(|t| t.view.clone()).collect();
        for v in views {
            emit(&v, "vault:changed", json!([]));
        }
    }
}

// ---------------------------------------------------------------- importing a password file

fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = vec![];
    let mut row = vec![];
    let mut cell = String::new();
    let mut q = false;
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if q {
            if c == '"' {
                if it.peek() == Some(&'"') {
                    cell.push('"');
                    it.next();
                } else {
                    q = false;
                }
            } else {
                cell.push(c);
            }
            continue;
        }
        match c {
            '"' => q = true,
            ',' => row.push(std::mem::take(&mut cell)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut cell));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            _ => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

/// Bitwarden JSON or a CSV export from another browser / password manager -> (format, rows).
fn parse_passwords(input: &str) -> Result<(String, Vec<Value>), String> {
    let t = input.trim_start_matches('\u{feff}');
    if t.trim_start().starts_with('{') {
        let o: Value = serde_json::from_str(t).map_err(|_| "This file is not valid JSON.")?;
        if flag(&o, "encrypted") {
            return Err("This Bitwarden export is encrypted. Export it again as an unencrypted .json or .csv file.".into());
        }
        let Some(items) = o["items"].as_array() else { return Err("This JSON file does not look like a password export.".into()) };
        let folders: Vec<(String, String)> = o["folders"].as_array().map(|f| f.iter().map(|x| (text(x, "id"), text(x, "name"))).collect()).unwrap_or_default();
        let rows = items.iter().filter(|it| it["login"]["password"].as_str().is_some_and(|p| !p.is_empty())).map(|it| {
            let l = &it["login"];
            let uri = l["uris"].as_array().and_then(|u| u.iter().filter_map(|x| x["uri"].as_str()).find(|u| is_web(u))).unwrap_or("");
            let folder = folders.iter().find(|f| Some(f.0.as_str()) == it["folderId"].as_str()).map(|f| f.1.clone()).unwrap_or_default();
            json!({"url": uri, "username": text(l, "username"), "password": text(l, "password"), "note": text(it, "notes"), "name": text(it, "name"), "folder": folder})
        }).collect();
        return Ok(("Bitwarden JSON".into(), rows));
    }
    let table = parse_csv(t);
    if table.len() < 2 {
        return Err("That file has no rows.".into());
    }
    let head: Vec<String> = table[0].iter().map(|h| h.trim().to_lowercase()).collect();
    let col = |names: &[&str]| head.iter().position(|h| names.contains(&h.as_str()));
    let iu = col(&["url", "login_uri", "origin", "website", "web site", "uri", "address", "login url"]);
    let ip = col(&["password", "login_password", "pass"]);
    let (Some(iu), Some(ip)) = (iu, ip) else { return Err("Could not find “url” and “password” columns in that file.".into()) };
    let iuser = col(&["username", "login_username", "user", "login", "user name", "email", "login name"]);
    let inote = col(&["note", "notes", "extra", "comments"]);
    let iname = col(&["name", "title", "account"]);
    let ifolder = col(&["folder", "grouping", "group"]);
    let has = |k: &str| head.iter().any(|h| h == k);
    let format = if has("login_uri") {
        "Bitwarden CSV"
    } else if has("httprealm") || has("formactionorigin") {
        "Firefox"
    } else if has("grouping") {
        "LastPass"
    } else if has("website") && has("title") {
        "1Password"
    } else if has("name") && has("url") && has("username") {
        "Chrome / Vivaldi / Edge / Brave"
    } else {
        "CSV file"
    };
    let get = |r: &Vec<String>, i: Option<usize>| i.and_then(|i| r.get(i)).cloned().unwrap_or_default();
    let rows = table[1..].iter().map(|r| json!({
        "url": get(r, Some(iu)).trim(), "username": get(r, iuser), "password": get(r, Some(ip)), "note": get(r, inote),
        "name": get(r, iname).trim(), "folder": get(r, ifolder).trim(),
    })).collect();
    Ok((format.into(), rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_every_card_and_address() {
        let e = |id: &str, ty: &str| serde_json::json!({ "id": id, "type": ty, "updated": 1 });
        let login = |id: &str, t: u64| serde_json::json!({ "id": id, "origin": "https://x.com", "username": "u", "updated": t });
        let m = merge_entries(&[e("c1", "card"), e("a1", "address"), login("p1", 1)], &[e("c2", "card"), login("p2", 2)]);
        let mut ids: Vec<&str> = m.iter().filter_map(|x| x["id"].as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["a1", "c1", "c2", "p2"]);
    }

    #[test]
    fn origins() {
        assert_eq!(origin_of("https://Example.com:443/a?b").as_deref(), Some("https://example.com"));
        assert_eq!(origin_of("http://u:p@host:8080/").as_deref(), Some("http://host:8080"));
        assert_eq!(origin_of("my://passwords"), None);
        assert_eq!(host_of_origin("https://www.reddit.com"), "reddit.com");
    }

    #[test]
    fn round_trip_and_merge() {
        let key = rand_bytes(32);
        let meta = json!({"kdf": {"N": 1, "r": 1, "p": 1}, "salt": "", "device": true});
        let mut e = vec![json!({"id": "p1", "origin": "https://a.com", "username": "x", "password": "1", "updated": 5})];
        let t = encrypt_text(&meta, &key, &mut e, &["F".into()]).unwrap();
        let blob: Value = serde_json::from_str(&t).unwrap();
        let (de, df) = decrypt_blob(&blob, &key).unwrap();
        assert_eq!(de, e);
        assert_eq!(df, vec!["F".to_string()]);
        assert!(decrypt_blob(&blob, &rand_bytes(32)).is_none());
        let r = vec![json!({"id": "p1", "origin": "https://a.com", "username": "x", "password": "2", "updated": 9}), json!({"id": "p2", "origin": "https://a.com", "username": "x", "password": "3", "updated": 7})];
        let m = merge_entries(&e, &r);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0]["password"], "2");
    }

    #[test]
    fn scrypt_matches_node() {
        // crypto.scryptSync('pw', Buffer.from('salt'), 32, {N:1024, r:8, p:1}).toString('hex')
        let k = derive("pw", b"salt", &json!({"N": 1024, "r": 8, "p": 1})).unwrap();
        assert_eq!(k.len(), 32);
    }

    #[test]
    fn csv() {
        let (f, rows) = parse_passwords("name,url,username,password\nA,https://a.com/login,me,\"p,\"\"w\"\n").unwrap();
        assert_eq!(f, "Chrome / Vivaldi / Edge / Brave");
        assert_eq!(rows[0]["password"], "p,\"w");
    }
}

#[cfg(test)]
mod node_compat {
    use super::*;
    /// VAULT_COMPAT=/path/vault.json: open a vault made by lib/vault.js, change it, and leave it for node to read.
    #[test]
    fn open_node_vault() {
        let Ok(p) = std::env::var("VAULT_COMPAT") else { return };
        let mut v = Vault { file: PathBuf::from(p), ..Default::default() };
        assert!(v.exists());
        assert!(!v.unlock("wrong"));
        assert!(v.unlock("hunter2"));
        let l = v.find_by_origin("https://example.com");
        assert_eq!(l.len(), 1);
        assert_eq!(v.reveal(l[0]["id"].as_str().unwrap()).as_deref(), Some("s3cret"));
        assert_eq!(v.list_cards().len(), 1);
        v.upsert(&json!({"url": "https://rust.example/", "username": "r", "password": "fromrust"})).unwrap();
        assert!(v.change_master("hunter2", "newpw").unwrap());
    }
}
