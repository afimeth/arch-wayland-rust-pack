//! Pure-Rust Wandesk AI Desktop Kernel (`wandesk-kernel`).
//! Replaces the Node.js/TypeScript kernel (`kernel/main.ts`, `kernel/syscalls/*`, `kernel/conv/*`,
//! `runtime/supervisor.ts`) with a single native multi-threaded Rust server supporting:
//! - SQLite3 (`libsqlite3.so` FFI) store for `conversations`, `messages`, `compactions`, `settings`, `tasks`
//! - Cloudflare `workerd` runtime supervisor (`/_wd/db` + isolated app sub-workers)
//! - App Registry, HMAC-SHA256 `appToken`, preset app seeding, and `sdk.js` injection
//! - Full syscall bridge (`/api/app/*`: `fs-*`, `proc-*`, `ui-*`, `db-*`, `ai-*`, `apps-*`, `asset`, `log`)
//! - Conversation HTTP & SSE engine (`/conv/api/*`)
//! - Realtime WebSocket shell bus (`WS /` RFC 6455 upgrade)
//! - Static SPA UI server (`$WANDESK_HOME/dist/ui`)

pub mod ai;
pub mod apps;
pub mod db;
pub mod runtime;

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::ai::{ModelConfig, complete_once, run_agent_loop};
use crate::apps::{
    WandeskPaths, app_asset, app_id_for_token, app_server_code, app_token, apps_block, get_app,
    language_block, list_apps, sdk_source, seed_preset_apps,
};
use crate::db::{SqlParam, SqliteDb};
use crate::runtime::WorkerdSupervisor;

const SETTING_KEYS: &[&str] = &[
    "driver",
    "url",
    "apiKey",
    "model",
    "system",
    "desktopName",
    "userAvatar",
    "agentName",
    "agentAvatar",
    "wallpaper",
    "language",
    "wandeskToken",
    "wandeskEmail",
    "wandeskNickname",
    "wandeskAvatar",
    "installSecret",
];

pub struct ManagedProc {
    pub id: String,
    pub app_id: String,
    pub cmd: String,
    pub pid: u32,
    pub started_at: u64,
    pub exited: Option<i32>,
    pub log: String,
    pub child: Option<Child>,
}

pub struct KernelState {
    pub paths: WandeskPaths,
    pub db: SqliteDb,
    pub runtime: WorkerdSupervisor,
    pub port: u16,
    pub ws_clients: Mutex<Vec<TcpStream>>,
    pub sse_clients: Mutex<Vec<TcpStream>>,
    pub procs: Mutex<HashMap<String, Arc<Mutex<ManagedProc>>>>,
    pub active_runs: Mutex<HashMap<String, String>>,
    pub next_proc_id: Mutex<u64>,
}

impl KernelState {
    pub fn new(paths: WandeskPaths, port: u16) -> Result<Arc<Self>, String> {
        seed_preset_apps(&paths);
        let db = SqliteDb::open(&paths.kernel_db_file)?;
        db.init_kernel_schema()?;
        // Reset interrupted running tasks on startup
        let _ = db.run(
            "UPDATE tasks SET status = 'error', error = 'Kernel restarted before completion', finished_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE status = 'running'",
            &[],
        );
        let runtime = WorkerdSupervisor::new(paths.clone());
        let state = Arc::new(Self {
            paths,
            db,
            runtime,
            port,
            ws_clients: Mutex::new(Vec::new()),
            sse_clients: Mutex::new(Vec::new()),
            procs: Mutex::new(HashMap::new()),
            active_runs: Mutex::new(HashMap::new()),
            next_proc_id: Mutex::new(0),
        });
        let _ = state.install_secret();
        Ok(state)
    }

    pub fn get_setting(&self, key: &str) -> String {
        if let Ok(Some(row)) = self.db.query_one(
            "SELECT value FROM settings WHERE key = ?",
            &[SqlParam::from(key)],
        ) {
            if let Some(Value::String(s)) = row.get("value") {
                return s.clone();
            }
        }
        String::new()
    }

    pub fn set_setting(&self, key: &str, value: &str) {
        let _ = self.db.run(
            "INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            &[SqlParam::from(key), SqlParam::from(value)],
        );
    }

    pub fn get_all_settings(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for &k in SETTING_KEYS {
            out.insert(k.to_string(), String::new());
        }
        if let Ok(rows) = self.db.query_all("SELECT key, value FROM settings", &[]) {
            for r in rows {
                if let (Some(Value::String(k)), Some(Value::String(v))) =
                    (r.get("key"), r.get("value"))
                {
                    if SETTING_KEYS.contains(&k.as_str()) {
                        out.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        out
    }

    pub fn lang(&self) -> String {
        let v = self.get_setting("language");
        if v == "en" {
            "en".to_string()
        } else {
            "zh".to_string()
        }
    }

    pub fn install_secret(&self) -> String {
        let cur = self.get_setting("installSecret");
        if cur.len() >= 32 {
            return cur;
        }
        let next = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        self.set_setting("installSecret", &next);
        next
    }

    pub fn model_config(&self) -> ModelConfig {
        let s = self.get_all_settings();
        let driver = s
            .get("driver")
            .filter(|v| !v.is_empty())
            .cloned()
            .or_else(|| std::env::var("RESP_DRIVER").ok())
            .unwrap_or_else(|| "responses".to_string());
        let url = s
            .get("url")
            .filter(|v| !v.is_empty())
            .cloned()
            .or_else(|| std::env::var("RESP_URL").ok())
            .unwrap_or_else(|| "https://api.openai.com/v1/responses".to_string());
        let api_key = s
            .get("apiKey")
            .filter(|v| !v.is_empty())
            .cloned()
            .or_else(|| std::env::var("RESP_API_KEY").ok())
            .or_else(|| std::env::var("OPENAI_API_KEY").ok())
            .unwrap_or_default();
        let model = s
            .get("model")
            .filter(|v| !v.is_empty())
            .cloned()
            .or_else(|| std::env::var("RESP_MODEL").ok())
            .unwrap_or_else(|| "gpt-5.4".to_string());
        let system = s
            .get("system")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| {
                "You are the built-in AI assistant of the Wandesk desktop environment (Pure-Rust Kernel).".to_string()
            });
        ModelConfig {
            driver,
            url,
            api_key,
            model,
            system,
        }
    }

    pub fn broadcast_ws(&self, event: &Value) {
        let payload = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_string());
        let frame = encode_ws_text_frame(&payload);
        let mut clients = self.ws_clients.lock().unwrap();
        clients.retain_mut(|stream| stream.write_all(&frame).is_ok() && stream.flush().is_ok());
    }

    pub fn broadcast_sse(&self, event_name: &str, data: &Value) {
        let payload = format!(
            "event: {}\ndata: {}\n\n",
            event_name,
            serde_json::to_string(data).unwrap_or_else(|_| "{}".to_string())
        );
        let bytes = payload.as_bytes();
        let mut clients = self.sse_clients.lock().unwrap();
        clients.retain_mut(|stream| stream.write_all(bytes).is_ok() && stream.flush().is_ok());
    }
}

fn now_iso() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let secs = (ms / 1000) as i64;
    let millis = (ms % 1000) as u32;
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let time_t_val = secs as libc::time_t;
        libc::gmtime_r(&time_t_val, &mut tm);
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec,
            millis
        )
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn encode_ws_text_frame(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut frame = Vec::with_capacity(len + 10);
    frame.push(0x81); // FIN + Text opcode
    if len < 126 {
        frame.push(len as u8);
    } else if len < 65536 {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(bytes);
    frame
}

fn ws_accept_key(client_key: &str) -> String {
    let mut hasher = Sha256::new();
    // Standard RFC 6455 SHA-1 is required by browsers for Sec-WebSocket-Accept
    let _ = &mut hasher;
    sha1_base64(&format!(
        "{}258EAFA5-E914-47DA-95CA-C5AB0DC85B11",
        client_key.trim()
    ))
}

fn sha1_base64(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (bytes.len() as u64) * 8;
    let mut msg = bytes.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(w[i]);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut digest = [0u8; 20];
    digest[0..4].copy_from_slice(&h0.to_be_bytes());
    digest[4..8].copy_from_slice(&h1.to_be_bytes());
    digest[8..12].copy_from_slice(&h2.to_be_bytes());
    digest[12..16].copy_from_slice(&h3.to_be_bytes());
    digest[16..20].copy_from_slice(&h4.to_be_bytes());
    base64::engine::general_purpose::STANDARD.encode(digest)
}

fn normalize_clean_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn safe_path_in_workspace(workspace: &Path, rel: &str) -> Result<PathBuf, String> {
    let joined = if Path::new(rel).is_absolute() {
        normalize_clean_path(Path::new(rel))
    } else {
        normalize_clean_path(&workspace.join(rel))
    };
    let ws_norm = normalize_clean_path(workspace);
    if joined == ws_norm || joined.starts_with(&ws_norm) {
        Ok(joined)
    } else {
        Err(format!("Path escapes WORKSPACE: {rel}"))
    }
}

fn parse_query_map(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let mut it = pair.splitn(2, '=');
        let k = url_decode(it.next().unwrap_or(""));
        let v = url_decode(it.next().unwrap_or(""));
        map.insert(k, v);
    }
    map
}

fn url_decode(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let raw = s.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'+' {
            bytes.push(b' ');
            i += 1;
        } else if raw[i] == b'%' && i + 2 < raw.len() {
            if let Ok(hex_str) = std::str::from_utf8(&raw[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex_str, 16) {
                    bytes.push(b);
                    i += 3;
                    continue;
                }
            }
            bytes.push(raw[i]);
            i += 1;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn send_json(stream: &mut TcpStream, status: u16, data: &Value) {
    let body = serde_json::to_vec(data).unwrap_or_else(|_| b"{}".to_vec());
    send_bytes(stream, status, "application/json; charset=utf-8", &body, &[]);
}

fn send_bytes(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    extra_headers: &[(&str, &str)],
) {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        409 => "Conflict",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let mut hdr = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, PUT, PATCH, DELETE, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization, x-wd-internal\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        hdr.push_str(&format!("{k}: {v}\r\n"));
    }
    hdr.push_str("\r\n");
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn mime_for_path(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        _ => "application/octet-stream",
    }
}

fn handle_client(mut stream: TcpStream, state: Arc<KernelState>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let Ok(peer_clone) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(peer_clone);

    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
        return;
    }
    let parts: Vec<&str> = req_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0].to_uppercase();
    let full_target = parts[1];
    let (pathname, query_str) = match full_target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (full_target, ""),
    };
    let query = parse_query_map(query_str);

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_lowercase(), v.trim().to_string());
        }
    }

    if method == "OPTIONS" {
        send_bytes(&mut stream, 204, "text/plain", b"", &[]);
        return;
    }

    // Check WebSocket upgrade
    if headers
        .get("upgrade")
        .map(|u| u.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false)
    {
        if let Some(ws_key) = headers.get("sec-websocket-key") {
            let accept = ws_accept_key(ws_key);
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            if stream.write_all(resp.as_bytes()).is_ok() && stream.flush().is_ok() {
                let _ = stream.set_read_timeout(None);
                let hello = encode_ws_text_frame(&json!({"type": "hello", "workspace": state.paths.workspace.to_string_lossy()}).to_string());
                let _ = stream.write_all(&hello);
                let _ = stream.flush();
                if let Ok(client_copy) = stream.try_clone() {
                    state.ws_clients.lock().unwrap().push(client_copy);
                }
                // Keep reading frames until disconnect
                let mut buf = [0u8; 1024];
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    // Check close opcode (0x08)
                    if (buf[0] & 0x0f) == 0x08 {
                        break;
                    }
                }
            }
        }
        return;
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
        .min(35 * 1024 * 1024);

    let mut body_bytes = vec![0u8; content_len];
    if content_len > 0 {
        let _ = reader.read_exact(&mut body_bytes);
    }

    let body_json = || -> Value {
        if body_bytes.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}))
        }
    };

    // Route dispatch
    if pathname == "/api/health" && method == "GET" {
        send_json(
            &mut stream,
            200,
            &json!({
                "ok": true,
                "engine": "wandesk-rs",
                "runtime": state.runtime.runtime_origin()
            }),
        );
        return;
    }

    if pathname == "/api/apps/sdk.js" && method == "GET" {
        let js = sdk_source(&state.lang());
        send_bytes(
            &mut stream,
            200,
            "text/javascript; charset=utf-8",
            js.as_bytes(),
            &[("Cache-Control", "no-store")],
        );
        return;
    }

    if pathname == "/api/apps" && method == "GET" {
        let apps = list_apps(&state.paths, &state.lang());
        send_json(
            &mut stream,
            200,
            &json!({
                "apps": apps,
                "runtime": state.runtime.runtime_origin()
            }),
        );
        return;
    }

    if pathname == "/api/apps/url" && method == "GET" {
        let app_id = query.get("appId").cloned().unwrap_or_default();
        let route = query
            .get("route")
            .cloned()
            .unwrap_or_else(|| "/".to_string());
        let Some(app) = get_app(&state.paths, &app_id, &state.lang()) else {
            send_json(&mut stream, 404, &json!({ "error": format!("App not found: {app_id}") }));
            return;
        };
        let Some(origin) = state.runtime.runtime_origin() else {
            send_json(&mut stream, 503, &json!({ "error": "App runtime is not ready" }));
            return;
        };
        let clean_route = if route.starts_with('/') {
            route
        } else {
            format!("/{route}")
        };
        let token = app_token(&state.install_secret(), &app.id);
        let url = format!("{origin}/a/{token}{clean_route}");
        send_json(&mut stream, 200, &json!({ "url": url }));
        return;
    }

    if pathname == "/api/apps/resolve-token" && method == "GET" {
        let token = query.get("token").cloned().unwrap_or_default();
        let ids: Vec<String> = list_apps(&state.paths, &state.lang())
            .into_iter()
            .map(|a| a.id)
            .collect();
        match app_id_for_token(&state.install_secret(), &token, &ids) {
            Some(app_id) => send_json(&mut stream, 200, &json!({ "appId": app_id })),
            None => send_json(&mut stream, 404, &json!({ "error": "Unknown app token" })),
        }
        return;
    }

    if pathname == "/api/apps/db" && method == "POST" {
        let b = body_json();
        match state.runtime.call_internal("/_wd/db", Some(b)) {
            Ok(res) => send_json(&mut stream, 200, &res),
            Err(e) => send_json(&mut stream, 400, &json!({ "error": e })),
        }
        return;
    }

    if pathname == "/api/apps/db/file" && method == "GET" {
        let app_id = query.get("appId").cloned().unwrap_or_default();
        if get_app(&state.paths, &app_id, &state.lang()).is_none() {
            send_json(&mut stream, 404, &json!({ "error": format!("App not found: {app_id}") }));
            return;
        }
        let opened = match state
            .runtime
            .call_internal("/_wd/db", Some(json!({ "appId": app_id, "action": "open" })))
        {
            Ok(v) => v,
            Err(e) => {
                send_json(&mut stream, 400, &json!({ "error": e }));
                return;
            }
        };
        let store_id = opened
            .get("storeId")
            .and_then(Value::as_str)
            .unwrap_or(&app_id);
        let file = state.runtime.store_file(store_id);
        match fs::read(&file) {
            Ok(bytes) => {
                let disp = format!("attachment; filename=\"{app_id}.sqlite\"");
                send_bytes(
                    &mut stream,
                    200,
                    "application/vnd.sqlite3",
                    &bytes,
                    &[("Content-Disposition", &disp)],
                );
            }
            Err(_) => send_json(&mut stream, 404, &json!({ "error": "Database file not yet created" })),
        }
        return;
    }

    // Internal endpoints called by workerd overseer (`/api/app/*`)
    if pathname.starts_with("/api/app/") {
        let expected_token = state.runtime.runtime_token();
        let got_token = headers.get("x-wd-internal").cloned().unwrap_or_default();
        if !expected_token.is_empty() && got_token != expected_token {
            send_json(&mut stream, 401, &json!({ "error": "Unauthorized" }));
            return;
        }

        if pathname == "/api/app/server-code" && method == "GET" {
            let app_id = query.get("id").cloned().unwrap_or_default();
            match app_server_code(&state.paths, &app_id, &state.lang()) {
                Some(v) => send_json(&mut stream, 200, &v),
                None => send_json(&mut stream, 404, &json!({ "error": format!("App not found: {app_id}") })),
            }
            return;
        }

        if method == "POST" {
            let action = &pathname["/api/app/".len()..];
            let body = body_json();
            handle_app_syscall(&mut stream, &state, action, &body);
            return;
        }
    }

    // Settings API
    if pathname == "/api/settings" && method == "GET" {
        let all = state.get_all_settings();
        let has_key = !all.get("apiKey").map(String::is_empty).unwrap_or(true);
        let masked_key = if has_key {
            let k = all.get("apiKey").unwrap();
            if k.len() > 8 {
                format!("{}••••{}", &k[..4], &k[k.len() - 4..])
            } else {
                "••••••••".to_string()
            }
        } else {
            String::new()
        };
        let cfg = state.model_config();
        let ready = cfg.is_complete();
        let mut resp = serde_json::to_value(&all).unwrap_or_else(|_| json!({}));
        resp["apiKey"] = Value::String(masked_key);
        resp["hasApiKey"] = Value::Bool(has_key);
        resp["ready"] = Value::Bool(ready);
        resp["workspace"] = Value::String(state.paths.workspace.to_string_lossy().into_owned());
        send_json(&mut stream, 200, &resp);
        return;
    }

    if pathname == "/api/settings" && method == "POST" {
        let b = body_json();
        let prev_lang = state.get_setting("language");
        if let Some(obj) = b.as_object() {
            for &k in SETTING_KEYS {
                if let Some(Value::String(val)) = obj.get(k) {
                    if k == "apiKey" && val.contains('•') {
                        continue;
                    }
                    state.set_setting(k, val.trim());
                }
            }
        }
        let next_lang = state.get_setting("language");
        if !next_lang.is_empty() && next_lang != prev_lang {
            state.broadcast_ws(&json!({ "type": "apps-changed" }));
        }
        state.broadcast_ws(&json!({ "type": "settings-changed" }));
        let cfg = state.model_config();
        send_json(&mut stream, 200, &json!({ "ok": true, "ready": cfg.is_complete() }));
        return;
    }

    if pathname == "/api/settings/test" && method == "POST" {
        let b = body_json();
        let current = state.model_config();
        let api_key = b
            .get("apiKey")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty() && !v.contains('•'))
            .map(|s| s.trim().to_string())
            .unwrap_or(current.api_key);
        let test_cfg = ModelConfig {
            driver: b
                .get("driver")
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .unwrap_or(&current.driver)
                .to_string(),
            url: b
                .get("url")
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .unwrap_or(&current.url)
                .trim()
                .to_string(),
            api_key,
            model: b
                .get("model")
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .unwrap_or(&current.model)
                .trim()
                .to_string(),
            system: "Reply with OK only.".to_string(),
        };
        let t0 = Instant::now();
        let input = vec![json!({ "role": "user", "content": "ping" })];
        match complete_once(&test_cfg, "Reply with OK only.", &input, false) {
            Ok(turn) => {
                send_json(
                    &mut stream,
                    200,
                    &json!({
                        "ok": true,
                        "ms": t0.elapsed().as_millis() as u64,
                        "reply": turn.text.chars().take(120).collect::<String>()
                    }),
                );
            }
            Err(e) => {
                send_json(
                    &mut stream,
                    200,
                    &json!({
                        "ok": false,
                        "ms": t0.elapsed().as_millis() as u64,
                        "error": e
                    }),
                );
            }
        }
        return;
    }

    if pathname == "/api/account" && method == "GET" {
        let s = state.get_all_settings();
        let token = s.get("wandeskToken").cloned().unwrap_or_default();
        send_json(
            &mut stream,
            200,
            &json!({
                "loggedIn": !token.is_empty(),
                "email": s.get("wandeskEmail").cloned().unwrap_or_default(),
                "nickname": s.get("wandeskNickname").cloned().unwrap_or_default(),
                "avatar": s.get("wandeskAvatar").cloned().unwrap_or_default(),
            }),
        );
        return;
    }

    if pathname == "/api/account/logout" && method == "POST" {
        for k in ["wandeskToken", "wandeskEmail", "wandeskNickname", "wandeskAvatar"] {
            state.set_setting(k, "");
        }
        state.broadcast_ws(&json!({ "type": "account-changed" }));
        send_json(&mut stream, 200, &json!({ "ok": true }));
        return;
    }

    // Conversation Engine API (`/conv/api/*`)
    if pathname.starts_with("/conv/api") {
        let sub = &pathname["/conv".len()..];
        handle_conv_api(&mut stream, &state, &method, sub, &query, &body_bytes);
        return;
    }

    // Static UI file server
    if method == "GET" {
        let rel = if pathname == "/" {
            "index.html"
        } else {
            pathname.trim_start_matches('/')
        };
        if !rel.contains("..") {
            let candidate = state.paths.ui_dist_dir.join(rel);
            let target = if candidate.is_file() {
                candidate
            } else {
                state.paths.ui_dist_dir.join("index.html")
            };
            if let Ok(bytes) = fs::read(&target) {
                send_bytes(&mut stream, 200, mime_for_path(&target), &bytes, &[]);
                return;
            }
        }
    }

    send_json(&mut stream, 404, &json!({ "error": "Not found" }));
}

fn handle_app_syscall(
    stream: &mut TcpStream,
    state: &Arc<KernelState>,
    action: &str,
    body: &Value,
) {
    let app_id = body
        .get("appId")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    match action {
        "db-opened" => {
            send_json(stream, 200, &json!({ "ok": true }));
        }
        "asset" => {
            let rel = body.get("path").and_then(Value::as_str).unwrap_or("");
            match app_asset(&state.paths, &app_id, rel, &state.lang()) {
                Some(b64) => send_json(stream, 200, &json!({ "data": b64 })),
                None => send_json(stream, 404, &json!({ "error": "Not found" })),
            }
        }
        "ai-tasks" => {
            let limit = body
                .get("limit")
                .and_then(Value::as_i64)
                .unwrap_or(50)
                .clamp(1, 200);
            let rows = state
                .db
                .query_all(
                    "SELECT * FROM tasks ORDER BY id DESC LIMIT ?",
                    &[SqlParam::Int(limit)],
                )
                .unwrap_or_default();
            send_json(stream, 200, &json!({ "tasks": rows }));
        }
        "ai-ask" => {
            let prompt = body.get("prompt").and_then(Value::as_str).unwrap_or("");
            let system = body.get("system").and_then(Value::as_str).unwrap_or("");
            let cfg = state.model_config();
            let instructions = if system.is_empty() {
                format!("You are executing an AI query for desktop app \"{app_id}\". Reply concisely.")
            } else {
                system.to_string()
            };
            let input = vec![json!({ "role": "user", "content": prompt })];
            match complete_once(&cfg, &instructions, &input, false) {
                Ok(turn) => send_json(stream, 200, &json!({ "text": turn.text })),
                Err(e) => send_json(stream, 400, &json!({ "error": e })),
            }
        }
        "ai-run" => {
            let prompt = body.get("prompt").and_then(Value::as_str).unwrap_or("");
            let system = body.get("system").and_then(Value::as_str).unwrap_or("");
            let max_rounds = body
                .get("maxRounds")
                .and_then(Value::as_u64)
                .unwrap_or(20) as usize;
            let cfg = state.model_config();
            let instructions = if system.is_empty() {
                format!(
                    "{}\n\n(Current call initiated by desktop app \"{}\".)",
                    cfg.system, app_id
                )
            } else {
                system.to_string()
            };
            let input = vec![json!({ "role": "user", "content": prompt })];
            match run_agent_loop(
                &cfg,
                &instructions,
                &input,
                &state.paths.workspace,
                max_rounds,
                |_, _| {},
            ) {
                Ok(turn) => send_json(
                    stream,
                    200,
                    &json!({ "text": turn.text, "steps": turn.items.len() }),
                ),
                Err(e) => send_json(stream, 400, &json!({ "error": e })),
            }
        }
        "fs-list" => {
            let rel = body.get("path").and_then(Value::as_str).unwrap_or(".");
            match safe_path_in_workspace(&state.paths.workspace, rel) {
                Ok(dir) => {
                    let mut out = Vec::new();
                    if let Ok(entries) = fs::read_dir(&dir) {
                        for entry in entries.flatten() {
                            let name = entry.file_name().to_string_lossy().into_owned();
                            let p = entry.path();
                            let meta = fs::metadata(&p).ok();
                            let kind = if meta.as_ref().map(|m| m.is_dir()).unwrap_or(false) {
                                "dir"
                            } else {
                                "file"
                            };
                            let size = meta
                                .as_ref()
                                .filter(|m| m.is_file())
                                .map(|m| m.len())
                                .unwrap_or(0);
                            let mtime = meta
                                .and_then(|m| m.modified().ok())
                                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                                .map(|d| d.as_millis() as u64)
                                .unwrap_or(0);
                            out.push(json!({
                                "name": name,
                                "kind": kind,
                                "size": size,
                                "mtime": mtime
                            }));
                        }
                    }
                    send_json(stream, 200, &json!({ "entries": out }));
                }
                Err(e) => send_json(stream, 400, &json!({ "error": e })),
            }
        }
        "fs-read" => {
            let rel = body.get("path").and_then(Value::as_str).unwrap_or("");
            match safe_path_in_workspace(&state.paths.workspace, rel)
                .and_then(|p| fs::read_to_string(p).map_err(|e| e.to_string()))
            {
                Ok(content) => send_json(stream, 200, &json!({ "content": content })),
                Err(e) => send_json(stream, 400, &json!({ "error": e })),
            }
        }
        "fs-read-b64" => {
            let rel = body.get("path").and_then(Value::as_str).unwrap_or("");
            match safe_path_in_workspace(&state.paths.workspace, rel)
                .and_then(|p| fs::read(p).map_err(|e| e.to_string()))
            {
                Ok(bytes) => {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                    send_json(stream, 200, &json!({ "data": b64 }));
                }
                Err(e) => send_json(stream, 400, &json!({ "error": e })),
            }
        }
        "fs-write" => {
            let rel = body.get("path").and_then(Value::as_str).unwrap_or("");
            let content = body.get("content").and_then(Value::as_str).unwrap_or("");
            match safe_path_in_workspace(&state.paths.workspace, rel) {
                Ok(file) => {
                    if let Some(parent) = file.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    match fs::write(&file, content) {
                        Ok(()) => {
                            if rel.starts_with("apps/") || rel.starts_with("apps\\") {
                                state.broadcast_ws(&json!({ "type": "apps-changed" }));
                            }
                            send_json(stream, 200, &json!({ "ok": true }));
                        }
                        Err(e) => send_json(stream, 400, &json!({ "error": e.to_string() })),
                    }
                }
                Err(e) => send_json(stream, 400, &json!({ "error": e })),
            }
        }
        "fs-write-b64" => {
            let rel = body.get("path").and_then(Value::as_str).unwrap_or("");
            let data = body.get("data").and_then(Value::as_str).unwrap_or("");
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
                send_json(stream, 400, &json!({ "error": "Invalid base64" }));
                return;
            };
            match safe_path_in_workspace(&state.paths.workspace, rel) {
                Ok(file) => {
                    if let Some(parent) = file.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    match fs::write(&file, bytes) {
                        Ok(()) => {
                            if rel.starts_with("apps/") || rel.starts_with("apps\\") {
                                state.broadcast_ws(&json!({ "type": "apps-changed" }));
                            }
                            send_json(stream, 200, &json!({ "ok": true }));
                        }
                        Err(e) => send_json(stream, 400, &json!({ "error": e.to_string() })),
                    }
                }
                Err(e) => send_json(stream, 400, &json!({ "error": e })),
            }
        }
        "fs-mkdir" => {
            let rel = body.get("path").and_then(Value::as_str).unwrap_or("");
            match safe_path_in_workspace(&state.paths.workspace, rel)
                .and_then(|p| fs::create_dir_all(p).map_err(|e| e.to_string()))
            {
                Ok(()) => send_json(stream, 200, &json!({ "ok": true })),
                Err(e) => send_json(stream, 400, &json!({ "error": e })),
            }
        }
        "fs-delete" => {
            let rel = body.get("path").and_then(Value::as_str).unwrap_or("");
            match safe_path_in_workspace(&state.paths.workspace, rel) {
                Ok(target) => {
                    if target == state.paths.workspace {
                        send_json(stream, 400, &json!({ "error": "Refusing to delete WORKSPACE root" }));
                        return;
                    }
                    let res = if target.is_dir() {
                        fs::remove_dir_all(&target)
                    } else {
                        fs::remove_file(&target)
                    };
                    match res {
                        Ok(()) => {
                            if rel.starts_with("apps/") || rel.starts_with("apps\\") {
                                state.broadcast_ws(&json!({ "type": "apps-changed" }));
                            }
                            send_json(stream, 200, &json!({ "ok": true }));
                        }
                        Err(e) => send_json(stream, 400, &json!({ "error": e.to_string() })),
                    }
                }
                Err(e) => send_json(stream, 400, &json!({ "error": e })),
            }
        }
        "proc-exec" => {
            let cmd = body.get("cmd").and_then(Value::as_str).unwrap_or("");
            let cwd_rel = body.get("cwd").and_then(Value::as_str).unwrap_or("");
            let cwd = if cwd_rel.is_empty() {
                state.paths.workspace.clone()
            } else {
                safe_path_in_workspace(&state.paths.workspace, cwd_rel)
                    .unwrap_or_else(|_| state.paths.workspace.clone())
            };
            let res = ai::tools_schema(false); // keep module active
            let _ = res;
            let output = Command::new("/bin/bash")
                .arg("-lc")
                .arg(cmd)
                .current_dir(cwd)
                .stdin(Stdio::null())
                .output();
            match output {
                Ok(out) => {
                    let stdout: String = String::from_utf8_lossy(&out.stdout)
                        .chars()
                        .take(512 * 1024)
                        .collect();
                    let stderr: String = String::from_utf8_lossy(&out.stderr)
                        .chars()
                        .take(512 * 1024)
                        .collect();
                    send_json(
                        stream,
                        200,
                        &json!({
                            "code": out.status.code().unwrap_or(-1),
                            "stdout": stdout,
                            "stderr": stderr
                        }),
                    );
                }
                Err(e) => send_json(stream, 400, &json!({ "error": e.to_string() })),
            }
        }
        "proc-spawn" => {
            let cmd = body
                .get("cmd")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let cwd_rel = body.get("cwd").and_then(Value::as_str).unwrap_or("");
            let cwd = if cwd_rel.is_empty() {
                state.paths.workspace.clone()
            } else {
                safe_path_in_workspace(&state.paths.workspace, cwd_rel)
                    .unwrap_or_else(|_| state.paths.workspace.clone())
            };
            let mut seq = state.next_proc_id.lock().unwrap();
            *seq += 1;
            let id = format!("p_{}", *seq);
            drop(seq);

            match Command::new("/bin/bash")
                .arg("-lc")
                .arg(&cmd)
                .current_dir(cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(mut child) => {
                    let pid = child.id();
                    let stdout = child.stdout.take();
                    let stderr = child.stderr.take();
                    let mp = Arc::new(Mutex::new(ManagedProc {
                        id: id.clone(),
                        app_id: app_id.clone(),
                        cmd: cmd.clone(),
                        pid,
                        started_at: now_ms(),
                        exited: None,
                        log: String::new(),
                        child: Some(child),
                    }));
                    state.procs.lock().unwrap().insert(id.clone(), mp.clone());

                    if let Some(mut out) = stdout {
                        let mp_out = mp.clone();
                        thread::spawn(move || {
                            let mut buf = [0u8; 4096];
                            while let Ok(n) = out.read(&mut buf) {
                                if n == 0 {
                                    break;
                                }
                                let s = String::from_utf8_lossy(&buf[..n]);
                                let mut g = mp_out.lock().unwrap();
                                g.log.push_str(&s);
                                if g.log.len() > 256 * 1024 {
                                    let drain = g.log.len() - 256 * 1024;
                                    g.log.drain(..drain);
                                }
                            }
                        });
                    }
                    if let Some(mut err) = stderr {
                        let mp_err = mp.clone();
                        thread::spawn(move || {
                            let mut buf = [0u8; 4096];
                            while let Ok(n) = err.read(&mut buf) {
                                if n == 0 {
                                    break;
                                }
                                let s = String::from_utf8_lossy(&buf[..n]);
                                let mut g = mp_err.lock().unwrap();
                                g.log.push_str(&s);
                                if g.log.len() > 256 * 1024 {
                                    let drain = g.log.len() - 256 * 1024;
                                    g.log.drain(..drain);
                                }
                            }
                        });
                    }
                    send_json(stream, 200, &json!({ "id": id, "pid": pid }));
                }
                Err(e) => send_json(stream, 400, &json!({ "error": e.to_string() })),
            }
        }
        "proc-list" => {
            let procs = state.procs.lock().unwrap();
            let mut list = Vec::new();
            for mp in procs.values() {
                let mut g = mp.lock().unwrap();
                if g.exited.is_none() {
                    if let Some(ref mut c) = g.child {
                        if let Ok(Some(status)) = c.try_wait() {
                            g.exited = Some(status.code().unwrap_or(-1));
                        }
                    }
                }
                list.push(json!({
                    "id": g.id,
                    "appId": g.app_id,
                    "cmd": g.cmd,
                    "pid": g.pid,
                    "startedAt": g.started_at,
                    "exited": g.exited
                }));
            }
            send_json(stream, 200, &json!({ "procs": list }));
        }
        "proc-log" => {
            let id = body.get("id").and_then(Value::as_str).unwrap_or("");
            let procs = state.procs.lock().unwrap();
            if let Some(mp) = procs.get(id) {
                let mut g = mp.lock().unwrap();
                if g.exited.is_none() {
                    if let Some(ref mut c) = g.child {
                        if let Ok(Some(status)) = c.try_wait() {
                            g.exited = Some(status.code().unwrap_or(-1));
                        }
                    }
                }
                send_json(stream, 200, &json!({ "log": g.log, "exited": g.exited }));
            } else {
                send_json(stream, 404, &json!({ "error": format!("Process not found: {id}") }));
            }
        }
        "proc-kill" => {
            let id = body.get("id").and_then(Value::as_str).unwrap_or("");
            let procs = state.procs.lock().unwrap();
            if let Some(mp) = procs.get(id) {
                let mut g = mp.lock().unwrap();
                if let Some(ref mut c) = g.child {
                    let _ = c.kill();
                }
                send_json(stream, 200, &json!({ "ok": true }));
            } else {
                send_json(stream, 200, &json!({ "ok": false }));
            }
        }
        "ui-toast" => {
            let text = body
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(200)
                .collect::<String>();
            let kind = body
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_string();
            state.broadcast_ws(&json!({
                "type": "toast",
                "appId": app_id,
                "text": text,
                "kind": kind
            }));
            send_json(stream, 200, &json!({ "ok": true }));
        }
        "ui-open-app" => {
            let target = body.get("target").and_then(Value::as_str).unwrap_or("");
            let route = body.get("route").and_then(Value::as_str);
            state.broadcast_ws(&json!({
                "type": "open-app",
                "appId": target,
                "route": route
            }));
            send_json(stream, 200, &json!({ "ok": true }));
        }
        "ui-open-external" => {
            let url = body.get("url").and_then(Value::as_str).unwrap_or("");
            if !url.starts_with("http://") && !url.starts_with("https://") {
                send_json(stream, 400, &json!({ "error": "Only http/https URLs are allowed" }));
                return;
            }
            let _ = Command::new("xdg-open")
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            send_json(stream, 200, &json!({ "ok": true }));
        }
        "apps-installed" => {
            let apps = list_apps(&state.paths, &state.lang());
            send_json(stream, 200, &json!({ "apps": apps }));
        }
        "apps-remove" => {
            let target_id = body.get("targetId").and_then(Value::as_str).unwrap_or("");
            let Some(app) = get_app(&state.paths, target_id, &state.lang()) else {
                send_json(stream, 404, &json!({ "error": format!("App not found: {target_id}") }));
                return;
            };
            let _ = fs::remove_dir_all(&app.dir);
            let _ = state.runtime.call_internal(
                "/_wd/db",
                Some(json!({ "appId": target_id, "action": "destroy" })),
            );
            state.broadcast_ws(&json!({ "type": "apps-changed" }));
            send_json(stream, 200, &json!({ "ok": true }));
        }
        "log" => {
            let level = body.get("level").and_then(Value::as_str).unwrap_or("info");
            let msg = body.get("msg").and_then(Value::as_str).unwrap_or("");
            println!("[app:{app_id}:{level}] {msg}");
            send_json(stream, 200, &json!({ "ok": true }));
        }
        _ => {
            send_json(stream, 404, &json!({ "error": format!("Unknown syscall: {action}") }));
        }
    }
}

fn handle_conv_api(
    stream: &mut TcpStream,
    state: &Arc<KernelState>,
    method: &str,
    sub: &str,
    _query: &HashMap<String, String>,
    body_bytes: &[u8],
) {
    let body_json = || -> Value {
        if body_bytes.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(body_bytes).unwrap_or_else(|_| json!({}))
        }
    };

    if method == "GET" && sub == "/api/health" {
        send_json(stream, 200, &json!({ "ok": true }));
        return;
    }

    if method == "GET" && sub == "/api/meta" {
        let cfg = state.model_config();
        send_json(
            stream,
            200,
            &json!({
                "model": cfg.model,
                "url": cfg.url,
                "default_workdir": state.paths.workspace.to_string_lossy()
            }),
        );
        return;
    }

    if method == "GET" && sub == "/api/events" {
        let hdr = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache, no-transform\r\nConnection: keep-alive\r\nAccess-Control-Allow-Origin: *\r\n\r\n";
        if stream.write_all(hdr.as_bytes()).is_ok() {
            let active: Vec<String> = state.active_runs.lock().unwrap().keys().cloned().collect();
            let init_msg = format!(
                "event: snapshot\ndata: {}\n\n",
                json!({ "active_thread_ids": active })
            );
            let _ = stream.write_all(init_msg.as_bytes());
            let _ = stream.flush();
            if let Ok(client_clone) = stream.try_clone() {
                state.sse_clients.lock().unwrap().push(client_clone);
            }
            // Hold stream open until client disconnects
            let _ = stream.set_read_timeout(None);
            let mut buf = [0u8; 256];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
            }
        }
        return;
    }

    if method == "GET" && sub == "/api/runs" {
        let active: Vec<String> = state.active_runs.lock().unwrap().keys().cloned().collect();
        send_json(stream, 200, &json!({ "active_thread_ids": active }));
        return;
    }

    if method == "GET" && sub == "/api/conversations" {
        let rows = state
            .db
            .query_all(
                "SELECT c.id, c.title, c.workdir, c.pinned, c.created_at, c.updated_at, c.usage_json, (SELECT COUNT(*) FROM messages m WHERE m.thread_id = c.id) AS message_count FROM conversations c ORDER BY c.pinned DESC, c.updated_at DESC",
                &[],
            )
            .unwrap_or_default();
        let items: Vec<Value> = rows
            .into_iter()
            .map(|r| {
                let usage: Value = r
                    .get("usage_json")
                    .and_then(Value::as_str)
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(Value::Null);
                let pinned = r.get("pinned").and_then(Value::as_i64).unwrap_or(0) != 0;
                json!({
                    "id": r.get("id").cloned().unwrap_or(Value::Null),
                    "title": r.get("title").cloned().unwrap_or(json!("New Conversation")),
                    "workdir": r.get("workdir").cloned().unwrap_or(json!("")),
                    "pinned": pinned,
                    "created_at": r.get("created_at").cloned().unwrap_or(json!("")),
                    "updated_at": r.get("updated_at").cloned().unwrap_or(json!("")),
                    "message_count": r.get("message_count").cloned().unwrap_or(json!(0)),
                    "usage": usage
                })
            })
            .collect();
        send_json(stream, 200, &json!({ "items": items }));
        return;
    }

    if method == "POST" && sub == "/api/conversations" {
        let b = body_json();
        let id = format!("conv_{}", Uuid::new_v4().simple());
        let title = b
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("New Conversation")
            .trim()
            .to_string();
        let workdir = b
            .get("workdir")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(String::from)
            .unwrap_or_else(|| state.paths.workspace.to_string_lossy().into_owned());
        let now = now_iso();
        if let Err(e) = state.db.run(
            "INSERT INTO conversations (id, title, workdir, pinned, context_json, usage_json, created_at, updated_at) VALUES (?, ?, ?, 0, '[]', NULL, ?, ?)",
            &[
                SqlParam::from(id.as_str()),
                SqlParam::from(title.as_str()),
                SqlParam::from(workdir.as_str()),
                SqlParam::from(now.as_str()),
                SqlParam::from(now.as_str()),
            ],
        ) {
            send_json(stream, 500, &json!({ "error": e }));
            return;
        }
        let conv = load_conversation_detail(&state.db, &id).unwrap_or_else(|| json!({ "id": id }));
        state.broadcast_sse("conversations.changed", &json!({ "thread_id": id, "reason": "create" }));
        send_json(stream, 201, &conv);
        return;
    }

    // Match `/api/conversations/<id>` and subroutes
    if let Some(rest) = sub.strip_prefix("/api/conversations/") {
        let parts: Vec<&str> = rest.split('/').collect();
        let thread_id = url_decode(parts[0]);

        if parts.len() == 1 {
            if method == "GET" {
                match load_conversation_detail(&state.db, &thread_id) {
                    Some(conv) => send_json(stream, 200, &conv),
                    None => send_json(stream, 404, &json!({ "error": "Conversation not found" })),
                }
                return;
            }
            if method == "PATCH" {
                let b = body_json();
                let now = now_iso();
                if let Some(title) = b.get("title").and_then(Value::as_str) {
                    let _ = state.db.run(
                        "UPDATE conversations SET title = ?, updated_at = ? WHERE id = ?",
                        &[
                            SqlParam::from(title.trim()),
                            SqlParam::from(now.as_str()),
                            SqlParam::from(thread_id.as_str()),
                        ],
                    );
                }
                if let Some(pinned) = b.get("pinned").and_then(Value::as_bool) {
                    let _ = state.db.run(
                        "UPDATE conversations SET pinned = ?, updated_at = ? WHERE id = ?",
                        &[
                            SqlParam::Int(if pinned { 1 } else { 0 }),
                            SqlParam::from(now.as_str()),
                            SqlParam::from(thread_id.as_str()),
                        ],
                    );
                }
                state.broadcast_sse(
                    "conversations.changed",
                    &json!({ "thread_id": thread_id, "reason": "update" }),
                );
                match load_conversation_detail(&state.db, &thread_id) {
                    Some(conv) => send_json(stream, 200, &conv),
                    None => send_json(stream, 404, &json!({ "error": "Conversation not found" })),
                }
                return;
            }
            if method == "DELETE" {
                let _ = state.db.run(
                    "DELETE FROM messages WHERE thread_id = ?",
                    &[SqlParam::from(thread_id.as_str())],
                );
                let _ = state.db.run(
                    "DELETE FROM compactions WHERE thread_id = ?",
                    &[SqlParam::from(thread_id.as_str())],
                );
                let _ = state.db.run(
                    "DELETE FROM conversations WHERE id = ?",
                    &[SqlParam::from(thread_id.as_str())],
                );
                state.broadcast_sse(
                    "conversations.changed",
                    &json!({ "thread_id": thread_id, "reason": "delete" }),
                );
                send_json(stream, 200, &json!({ "ok": true }));
                return;
            }
        } else if parts.len() == 2 && parts[1] == "stop" && method == "POST" {
            state.active_runs.lock().unwrap().remove(&thread_id);
            send_json(stream, 200, &json!({ "ok": true, "stopping": true }));
            return;
        } else if parts.len() == 2 && parts[1] == "messages" && method == "POST" {
            let b = body_json();
            let text = b
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if text.is_empty() {
                send_json(stream, 400, &json!({ "error": "Message must not be empty" }));
                return;
            }

            let Some(conv) = load_conversation_detail(&state.db, &thread_id) else {
                send_json(stream, 404, &json!({ "error": "Conversation not found" }));
                return;
            };

            let user_item = json!({
                "type": "message",
                "id": format!("msg_{}", Uuid::new_v4().simple()),
                "role": "user",
                "status": "completed",
                "content": [{ "type": "input_text", "text": text }]
            });

            append_conversation_items(&state.db, &thread_id, &[user_item.clone()], None);
            // Update title if still default
            if conv.get("title").and_then(Value::as_str) == Some("New Conversation") {
                let short_title: String = text.chars().take(24).collect();
                let _ = state.db.run(
                    "UPDATE conversations SET title = ? WHERE id = ?",
                    &[
                        SqlParam::from(short_title.as_str()),
                        SqlParam::from(thread_id.as_str()),
                    ],
                );
            }

            // Stream SSE back to caller
            let hdr = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache, no-transform\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\n\r\n";
            if stream.write_all(hdr.as_bytes()).is_err() {
                return;
            }
            let write_sse = |st: &mut TcpStream, ev: &str, data: &Value| {
                let msg = format!("event: {ev}\ndata: {}\n\n", data);
                let _ = st.write_all(msg.as_bytes());
                let _ = st.flush();
            };

            let updated_conv =
                load_conversation_detail(&state.db, &thread_id).unwrap_or_else(|| conv.clone());
            write_sse(stream, "accepted", &json!({ "conversation": updated_conv }));

            let cfg = state.model_config();
            let instructions = format!(
                "{}{}{}",
                cfg.system,
                apps_block(&state.paths, &state.lang()),
                language_block()
            );
            let ctx = updated_conv
                .get("context")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();

            state
                .active_runs
                .lock()
                .unwrap()
                .insert(thread_id.clone(), now_iso());
            state.broadcast_sse(
                "run.state",
                &json!({ "thread_id": thread_id, "active": true }),
            );

            let run_res = run_agent_loop(
                &cfg,
                &instructions,
                &ctx,
                &state.paths.workspace,
                25,
                |ev, data| {
                    write_sse(stream, ev, data);
                },
            );

            state.active_runs.lock().unwrap().remove(&thread_id);
            state.broadcast_sse(
                "run.state",
                &json!({ "thread_id": thread_id, "active": false }),
            );

            match run_res {
                Ok(turn) => {
                    append_conversation_items(
                        &state.db,
                        &thread_id,
                        &turn.items,
                        Some(&turn.usage),
                    );
                    if let Some(final_conv) = load_conversation_detail(&state.db, &thread_id) {
                        write_sse(stream, "snapshot", &json!({ "conversation": final_conv }));
                    }
                    state.broadcast_sse(
                        "conversations.changed",
                        &json!({ "thread_id": thread_id, "reason": "turn" }),
                    );
                }
                Err(e) => {
                    write_sse(stream, "error", &json!({ "message": e }));
                }
            }
            return;
        }
    }

    send_json(stream, 404, &json!({ "error": "Not found" }));
}

fn load_conversation_detail(db: &SqliteDb, id: &str) -> Option<Value> {
    let row = db
        .query_one(
            "SELECT * FROM conversations WHERE id = ?",
            &[SqlParam::from(id)],
        )
        .ok()??;
    let msg_rows = db
        .query_all(
            "SELECT seq, item_json, created_at FROM messages WHERE thread_id = ? ORDER BY seq ASC",
            &[SqlParam::from(id)],
        )
        .unwrap_or_default();
    let messages: Vec<Value> = msg_rows
        .into_iter()
        .map(|m| {
            let item: Value = m
                .get("item_json")
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_else(|| json!({}));
            json!({
                "seq": m.get("seq").cloned().unwrap_or(json!(0)),
                "item": item,
                "created_at": m.get("created_at").cloned().unwrap_or(json!(""))
            })
        })
        .collect();
    let context: Vec<Value> = row
        .get("context_json")
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let usage: Value = row
        .get("usage_json")
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let pinned = row.get("pinned").and_then(Value::as_i64).unwrap_or(0) != 0;

    Some(json!({
        "id": id,
        "title": row.get("title").cloned().unwrap_or(json!("New Conversation")),
        "workdir": row.get("workdir").cloned().unwrap_or(json!("")),
        "pinned": pinned,
        "created_at": row.get("created_at").cloned().unwrap_or(json!("")),
        "updated_at": row.get("updated_at").cloned().unwrap_or(json!("")),
        "message_count": messages.len(),
        "messages": messages,
        "context": context,
        "compactions": [],
        "usage": usage
    }))
}

fn append_conversation_items(
    db: &SqliteDb,
    thread_id: &str,
    items: &[Value],
    usage: Option<&Value>,
) {
    let Some(conv) = load_conversation_detail(db, thread_id) else {
        return;
    };
    let mut seq = conv
        .get("message_count")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let mut context = conv
        .get("context")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let now = now_iso();
    for item in items {
        seq += 1;
        let item_str = serde_json::to_string(item).unwrap_or_else(|_| "{}".to_string());
        let _ = db.run(
            "INSERT INTO messages (thread_id, seq, item_json, created_at) VALUES (?, ?, ?, ?)",
            &[
                SqlParam::from(thread_id),
                SqlParam::Int(seq),
                SqlParam::from(item_str.as_str()),
                SqlParam::from(now.as_str()),
            ],
        );
        context.push(item.clone());
    }
    let ctx_str = serde_json::to_string(&context).unwrap_or_else(|_| "[]".to_string());
    if let Some(u) = usage {
        let u_str = serde_json::to_string(u).unwrap_or_else(|_| "null".to_string());
        let _ = db.run(
            "UPDATE conversations SET context_json = ?, usage_json = ?, updated_at = ? WHERE id = ?",
            &[
                SqlParam::from(ctx_str.as_str()),
                SqlParam::from(u_str.as_str()),
                SqlParam::from(now.as_str()),
                SqlParam::from(thread_id),
            ],
        );
    } else {
        let _ = db.run(
            "UPDATE conversations SET context_json = ?, updated_at = ? WHERE id = ?",
            &[
                SqlParam::from(ctx_str.as_str()),
                SqlParam::from(now.as_str()),
                SqlParam::from(thread_id),
            ],
        );
    }
}

fn run_self_verification() -> Result<(), String> {
    let paths = WandeskPaths::resolve();
    let state = KernelState::new(paths.clone(), 9600)?;
    let apps = list_apps(&paths, &state.lang());
    let token = app_token(&state.install_secret(), "assistant");
    let sdk = sdk_source("en");
    if sdk.len() < 100 {
        return Err("SDK source generation failed".to_string());
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "ok": true,
            "engine": "wandesk-kernel-rust",
            "workspace": paths.workspace.to_string_lossy(),
            "kernel_db": paths.kernel_db_file.to_string_lossy(),
            "apps_discovered": apps.len(),
            "app_ids": apps.iter().map(|a| a.id.clone()).collect::<Vec<_>>(),
            "sample_hmac_token": token,
            "ws_accept_rfc6455_check": ws_accept_key("dGhlIHNhbXBsZSBub25jZQ==") == "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=",
        }))
        .unwrap()
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--verify" || a == "--check") {
        if let Err(e) = run_self_verification() {
            eprintln!("Verification failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    let port: u16 = std::env::var("WANDESK_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(9600);

    let paths = WandeskPaths::resolve();
    let state = match KernelState::new(paths, port) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[wandesk-rs] Failed to initialize kernel state: {e}");
            std::process::exit(1);
        }
    };

    let addr = format!("127.0.0.1:{port}");
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[wandesk-rs] Failed to bind http://{addr}: {e}");
            std::process::exit(1);
        }
    };

    println!("[wandesk-rs] Pure-Rust Kernel listening on http://{addr}");
    println!(
        "[wandesk-rs] Workspace: {}",
        state.paths.workspace.display()
    );

    // Spawn workerd runtime supervisor in background
    let state_rt = state.clone();
    thread::spawn(move || {
        state_rt.runtime.start(port);
    });

    for stream in listener.incoming().flatten() {
        let st = state.clone();
        thread::spawn(move || {
            handle_client(stream, st);
        });
    }
}
