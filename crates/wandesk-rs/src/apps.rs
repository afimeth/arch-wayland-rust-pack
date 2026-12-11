//! Wandesk paths, app registry scanner (`apps/<id>/app.json`), HMAC token derivation,
//! preset app seeding, and frontend `sdk.js` generator in pure Rust.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct WandeskPaths {
    pub home: PathBuf,
    pub workspace: PathBuf,
    pub apps_dir: PathBuf,
    pub kernel_dir: PathBuf,
    pub kernel_db_file: PathBuf,
    pub preset_apps_dir: PathBuf,
    pub ui_dist_dir: PathBuf,
}

impl WandeskPaths {
    pub fn resolve() -> Self {
        let home = std::env::var("WANDESK_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/home/user/.local/opt/wandesk"));
        let user_home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/home/user"));
        let workspace = std::env::var("WANDESK_WORKSPACE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| user_home.join(".local/share/wandesk-ps4"));
        let apps_dir = workspace.join("apps");
        let kernel_dir = workspace.join(".wandesk");
        let kernel_db_file = kernel_dir.join("kernel.db");
        let preset_apps_dir = std::env::var("WANDESK_PRESETS")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join("apps"));
        let ui_dist_dir = std::env::var("WANDESK_UI_DIST")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join("dist/ui"));

        let _ = fs::create_dir_all(&workspace);
        let _ = fs::create_dir_all(&apps_dir);
        let _ = fs::create_dir_all(&kernel_dir);
        let _ = fs::create_dir_all(kernel_dir.join("files"));

        Self {
            home,
            workspace,
            apps_dir,
            kernel_dir,
            kernel_db_file,
            preset_apps_dir,
            ui_dist_dir,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppInfo {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub description: String,
    pub mounts: HashMap<String, String>,
    pub version: String,
    pub author: String,
    pub dir: PathBuf,
    pub doc: String,
}

pub fn hmac_sha256_hex(secret: &str, data: &str) -> String {
    let mut key_block = [0u8; 64];
    let key_bytes = secret.as_bytes();
    if key_bytes.len() > 64 {
        let hashed = Sha256::digest(key_bytes);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key_bytes.len()].copy_from_slice(key_bytes);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data.as_bytes());
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let final_hash = outer.finalize();

    let mut hex = String::with_capacity(64);
    for b in final_hash {
        hex.push_str(&format!("{:02x}", b));
    }
    hex
}

pub fn app_token(install_secret: &str, app_id: &str) -> String {
    let full = hmac_sha256_hex(install_secret, app_id);
    full.chars().take(32).collect()
}

pub fn app_id_for_token(install_secret: &str, token: &str, ids: &[String]) -> Option<String> {
    let want = token.to_lowercase();
    ids.iter()
        .find(|id| app_token(install_secret, id) == want)
        .cloned()
}

fn localize(raw: &Value, lang: &str) -> String {
    match raw {
        Value::String(s) => s.clone(),
        Value::Object(map) => {
            if let Some(Value::String(s)) = map.get(lang) {
                return s.clone();
            }
            if let Some(Value::String(s)) = map.get("zh") {
                return s.clone();
            }
            if let Some(Value::String(s)) = map.get("en") {
                return s.clone();
            }
            for v in map.values() {
                if let Value::String(s) = v {
                    return s.clone();
                }
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn first_paragraph(doc: &str) -> String {
    let lines: Vec<&str> = doc.lines().collect();
    let mut i = 0;
    while i < lines.len() && (lines[i].trim().is_empty() || lines[i].trim_start().starts_with('#')) {
        i += 1;
    }
    let mut out = Vec::new();
    while i < lines.len() && !lines[i].trim().is_empty() && !lines[i].trim_start().starts_with('#') {
        out.push(lines[i].trim());
        i += 1;
    }
    out.join(" ")
}

fn is_valid_app_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 64 {
        return false;
    }
    let mut chars = id.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub fn read_manifest(dir: &Path, lang: &str) -> Option<AppInfo> {
    let manifest_path = dir.join("app.json");
    let raw_str = fs::read_to_string(&manifest_path).ok()?;
    let raw: Value = serde_json::from_str(&raw_str).ok()?;
    let fallback_id = dir.file_name()?.to_string_lossy().to_lowercase();
    let id = raw
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or(&fallback_id)
        .to_lowercase();
    if !is_valid_app_id(&id) {
        return None;
    }
    if !dir.join("server.js").exists() {
        return None;
    }

    let mut mounts = HashMap::new();
    if let Some(Value::Object(m)) = raw.get("mounts") {
        for key in ["window", "panel"] {
            if let Some(Value::String(route)) = m.get(key) {
                if route.starts_with('/') && !route.contains("..") {
                    mounts.insert(key.to_string(), route.clone());
                }
            }
        }
    }
    if !mounts.contains_key("window") && !mounts.contains_key("panel") {
        mounts.insert("window".to_string(), "/".to_string());
    }

    let mut doc = String::new();
    if lang == "en" {
        if let Ok(d) = fs::read_to_string(dir.join("APP.en.md")) {
            doc = d;
        }
    }
    if doc.is_empty() {
        if let Ok(d) = fs::read_to_string(dir.join("APP.md")) {
            doc = d;
        }
    }

    let mut name = raw
        .get("name")
        .map(|v| localize(v, lang))
        .unwrap_or_default();
    if name.is_empty() {
        name = id.clone();
    }
    name = name.chars().take(32).collect();

    let icon = raw
        .get("icon")
        .and_then(Value::as_str)
        .unwrap_or("📦")
        .chars()
        .take(8)
        .collect::<String>();

    let mut description = raw
        .get("description")
        .map(|v| localize(v, lang))
        .unwrap_or_default();
    if description.is_empty() {
        description = first_paragraph(&doc);
    }
    description = description.chars().take(200).collect();

    let version = raw
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let author = raw
        .get("author")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(40)
        .collect::<String>();

    Some(AppInfo {
        id,
        name,
        icon,
        description,
        mounts,
        version,
        author,
        dir: dir.to_path_buf(),
        doc,
    })
}

pub fn list_apps(paths: &WandeskPaths, lang: &str) -> Vec<AppInfo> {
    let Ok(entries) = fs::read_dir(&paths.apps_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with('_') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            if let Some(app) = read_manifest(&path, lang) {
                out.push(app);
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn get_app(paths: &WandeskPaths, app_id: &str, lang: &str) -> Option<AppInfo> {
    if !is_valid_app_id(app_id) {
        return None;
    }
    list_apps(paths, lang).into_iter().find(|a| a.id == app_id)
}

pub fn app_server_code(paths: &WandeskPaths, app_id: &str, lang: &str) -> Option<Value> {
    let app = get_app(paths, app_id, lang)?;
    let code = fs::read_to_string(app.dir.join("server.js")).ok()?;
    let hash = Sha256::digest(code.as_bytes());
    let mut version = String::with_capacity(16);
    for b in &hash[..8] {
        version.push_str(&format!("{:02x}", b));
    }
    Some(json!({ "code": code, "version": version }))
}

pub fn app_asset(paths: &WandeskPaths, app_id: &str, rel: &str, lang: &str) -> Option<String> {
    let app = get_app(paths, app_id, lang)?;
    let base = app.dir.join("public");
    let clean_rel = rel.trim_start_matches('/');
    if clean_rel.contains("..") {
        return None;
    }
    let abs = base.join(clean_rel);
    let meta = fs::metadata(&abs).ok()?;
    if !meta.is_file() || meta.len() > 20 * 1024 * 1024 {
        return None;
    }
    let bytes = fs::read(&abs).ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(bytes))
}

pub fn apps_block(paths: &WandeskPaths, lang: &str) -> String {
    let apps = list_apps(paths, lang);
    if apps.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = apps
        .iter()
        .map(|a| {
            if a.description.is_empty() {
                format!("- {} {} ({})", a.icon, a.name, a.id)
            } else {
                format!("- {} {} ({}): {}", a.icon, a.name, a.id, a.description)
            }
        })
        .collect();
    format!(
        "\n\n# Installed apps on the desktop (injected by the kernel)\nEach directory under apps/<id>/ in the workspace is one app; APP.md in each directory is its full description — read it when you need detail.\n{}",
        lines.join("\n")
    )
}

pub fn language_block() -> &'static str {
    "\n\n# User interface language\nThe user's interface language is English. Reply in English unless the user writes in another language."
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

pub fn seed_preset_apps(paths: &WandeskPaths) {
    let Ok(entries) = fs::read_dir(&paths.preset_apps_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let from = entry.path();
        if !from.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let to = paths.apps_dir.join(&name);
        if !to.exists() {
            if let Err(e) = copy_dir_recursive(&from, &to) {
                eprintln!("[apps] failed to seed {:?}: {e}", name);
            } else {
                println!("[apps] preset app seeded: apps/{}", name.to_string_lossy());
            }
        }
    }
}

pub fn sdk_source(lang: &str) -> String {
    let html_lang = if lang == "en" { "en" } else { "zh-CN" };
    let lang_json = serde_json::to_string(lang).unwrap_or_else(|_| "\"en\"".to_string());
    let html_lang_json = serde_json::to_string(html_lang).unwrap_or_else(|_| "\"en\"".to_string());
    format!(
        r#"(() => {{
  try {{ document.documentElement.lang = {html_lang_json}; }} catch {{}}
  const pending = new Map();
  let seq = 0;

  const call = (method, params) => new Promise((resolve, reject) => {{
    const id = ++seq;
    pending.set(id, {{ resolve, reject }});
    parent.postMessage({{ __wandesk: true, id, method, params }}, "*");
    setTimeout(() => {{
      if (pending.has(id)) {{ pending.delete(id); reject(new Error("Shell did not respond: " + method)); }}
    }}, 15000);
  }});

  window.addEventListener("message", (e) => {{
    const msg = e.data;
    if (!msg || msg.__wandesk !== true) return;
    if (msg.id && pending.has(msg.id)) {{
      const {{ resolve, reject }} = pending.get(msg.id);
      pending.delete(msg.id);
      msg.error ? reject(new Error(msg.error)) : resolve(msg.result);
      return;
    }}
    if (msg.event) for (const fn of (listeners.get(msg.event) || [])) {{ try {{ fn(msg.payload); }} catch {{}} }}
  }});

  const listeners = new Map();

  window.wandesk = {{
    lang: {lang_json},
    context: () => call("context", {{}}),
    ui: {{
      toast: (text, kind) => call("toast", {{ text, kind }}),
      confirm: (text) => call("confirm", {{ text }}),
      title: (text) => call("title", {{ text }}),
      openApp: (appId, route) => call("openApp", {{ appId, route }}),
      openExternal: (url) => call("openExternal", {{ url }}),
      copyText: (text) => call("copyText", {{ text }}),
      close: () => call("close", {{}}),
    }},
    web: {{
      available: () => call("web.available", {{}}).then((r) => r.available),
      open: (url) => call("web.create", {{ url }}),
      close: (id) => call("web.destroy", {{ id }}),
      place: (id, rect) => call("web.place", {{ id, rect }}),
      navigate: (id, url) => call("web.call", {{ id, method: "navigate", args: [url] }}),
      back: (id) => call("web.call", {{ id, method: "back" }}),
      forward: (id) => call("web.call", {{ id, method: "forward" }}),
      reload: (id, hard) => call("web.call", {{ id, method: "reload", args: [Boolean(hard)] }}),
      stop: (id) => call("web.call", {{ id, method: "stop" }}),
      zoom: (id, factor) => call("web.call", {{ id, method: "zoom", args: [factor] }}),
      find: (id, text, forward, next) => call("web.call", {{ id, method: "find", args: [text, forward, next] }}),
      stopFind: (id) => call("web.call", {{ id, method: "stopFind" }}),
      devtools: (id) => call("web.call", {{ id, method: "devtools" }}),
      print: (id) => call("web.call", {{ id, method: "print" }}),
      text: (id) => call("web.call", {{ id, method: "text" }}).then((r) => r.text),
      html: (id) => call("web.call", {{ id, method: "html" }}).then((r) => r.html),
      execute: (id, code) => call("web.call", {{ id, method: "execute", args: [code] }}).then((r) => r.result),
      capture: (id) => call("web.call", {{ id, method: "capture" }}).then((r) => r.data),
      state: (id) => call("web.call", {{ id, method: "state" }}),
    }},
    on: (event, fn) => {{
      if (!listeners.has(event)) listeners.set(event, new Set());
      listeners.get(event).add(fn);
      return () => listeners.get(event).delete(fn);
    }},
    emit: (event, payload) => call("emit", {{ event, payload }}),
  }};
}})();"#
    )
}
