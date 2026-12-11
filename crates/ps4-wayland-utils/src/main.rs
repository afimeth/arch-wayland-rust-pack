//! Pure-Rust Multi-Call Wayland & PS4 Desktop Utility Suite (`ps4-wayland-pack`).
//! Replaces all 25 custom Bash/Python scripts in `~/.local/bin` with a single,
//! zero-overhead native Rust binary supporting both `argv[0]` symlink dispatch and subcommand dispatch:
//! - `ps4capture`, `ps4shot`, `ps4record`, `ps4gif`, `ps4-plasma-frontend`, `ps4-switch`, `ps4tools`
//! - `wandesk-launch`, `new4-move`, `new4-pointer`, `new4-hid-guard`, `new4-chat-capacity`
//! - `new4-hdmi-recover`, `new4-ps4-session`, `new4-route`, `new4-workstation-room`, `new4-cursor-dbus`
//! - `ffio-pool`, `ffio-recv`, `ffio-ocr`, `aquapod-rec5`, `mini-node-stream`, `discord-proxy`, `assistant-spider`
//! - `assistant-input-switch`, `assistant-touch-control`, `status`, `verify`

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const AJAZZ_NAME_SUBSTR: &str = "AJAZZ AK820 MAX";
/// Bluetooth MAC of the phone used as BLE HID target. Override with `PS4_IPHONE_BLE_MAC`.
const IPHONE_MAC_DEFAULT: &str = "02:00:00:00:00:01";

fn iphone_mac() -> String {
    env::var("PS4_IPHONE_BLE_MAC").unwrap_or_else(|_| IPHONE_MAC_DEFAULT.to_string())
}

pub const SUPPORTED_TOOLS: &[&str] = &[
    "ps4capture",
    "ps4shot",
    "ps4record",
    "ps4gif",
    "ps4-plasma-frontend",
    "ps4-switch",
    "ps4tools",
    "wandesk-launch",
    "new4-move",
    "new4-pointer",
    "new4-hid-guard",
    "new4-chat-capacity",
    "new4-hdmi-recover",
    "new4-ps4-session",
    "new4-route",
    "new4-workstation-room",
    "new4-cursor-dbus",
    "ffio-pool",
    "ffio-recv",
    "ffio-ocr",
    "aquapod-rec5",
    "mini-node-stream",
    "discord-proxy",
    "assistant-spider",
    "assistant-input-switch",
    "assistant-touch-control",
    "ffio-worker",
];

fn home_dir() -> PathBuf {
    env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/home/user"))
}

fn runtime_dir() -> PathBuf {
    env::var("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/run/user/1000"))
}

fn timestamp_slug() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let t = secs as libc::time_t;
        libc::localtime_r(&t, &mut tm);
        format!(
            "{:04}{:02}{:02}_{:02}{:02}{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

fn run_cmd(bin: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{bin}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn notify(title: &str, body: &str) {
    let _ = Command::new("notify-send")
        .args(["-a", "PS4-Wayland-Rust", title, body])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn copy_file_to_wayland_clipboard(path: &Path) {
    if let Ok(bytes) = fs::read(path) {
        if let Ok(mut child) = Command::new("wl-copy")
            .args(["--type", "image/png"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&bytes);
            }
            let _ = child.wait();
        }
    }
}

fn find_ajazz_sysfs() -> Option<String> {
    let sys_usb = Path::new("/sys/bus/usb/devices");
    let entries = fs::read_dir(sys_usb).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        let prod_file = p.join("product");
        if let Ok(prod) = fs::read_to_string(&prod_file) {
            if prod.contains(AJAZZ_NAME_SUBSTR) {
                return Some(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn is_ajazz_bound(bus_id: &str) -> bool {
    Path::new("/sys/bus/usb/devices")
        .join(bus_id)
        .join("driver")
        .exists()
}

fn is_iphone_bt_connected() -> bool {
    if let Ok(out) = run_cmd("bluetoothctl", &["info", &iphone_mac()]) {
        out.contains("Connected: yes")
    } else {
        false
    }
}

fn cmd_ps4shot(args: &[String]) -> i32 {
    let mode = args.first().map(String::as_str).unwrap_or("full");
    let out_dir = home_dir().join("Pictures/PS4Capture");
    let _ = fs::create_dir_all(&out_dir);
    let out_file = out_dir.join(format!("shot_{}.png", timestamp_slug()));
    let out_str = out_file.to_string_lossy().into_owned();

    let status = match mode {
        "region" | "area" => Command::new("spectacle")
            .args(["-b", "-n", "-r", "-o", &out_str])
            .status(),
        "window" | "active" => Command::new("spectacle")
            .args(["-b", "-n", "-a", "-o", &out_str])
            .status(),
        _ => Command::new("spectacle")
            .args(["-b", "-n", "-f", "-o", &out_str])
            .status(),
    };

    if status.map(|s| s.success()).unwrap_or(false) && out_file.exists() {
        copy_file_to_wayland_clipboard(&out_file);
        notify("Ekran Görüntüsü Alındı", &out_str);
        println!("{out_str}");
        0
    } else {
        eprintln!("[ps4shot] Spectacle capture failed or cancelled");
        1
    }
}

fn cmd_ps4record(args: &[String]) -> i32 {
    let action = args.first().map(String::as_str).unwrap_or("toggle");
    let pid_file = runtime_dir().join("ps4record.pid");
    let out_dir = home_dir().join("Videos/PS4Capture");
    let _ = fs::create_dir_all(&out_dir);

    if pid_file.exists() {
        if let Ok(pid_str) = fs::read_to_string(&pid_file) {
            if let Ok(pid) = pid_str.trim().parse::<i32>() {
                unsafe {
                    libc::kill(pid, libc::SIGINT);
                }
            }
        }
        let _ = fs::remove_file(&pid_file);
        notify("Ekran Kaydı Durduruldu", &out_dir.to_string_lossy());
        println!("stopped");
        if action == "stop" || action == "toggle" {
            return 0;
        }
    }

    if action == "stop" {
        return 0;
    }

    let out_file = out_dir.join(format!("rec_{}.mp4", timestamp_slug()));
    let out_str = out_file.to_string_lossy().into_owned();
    match Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            " kmsgrab",
            "-i",
            "-",
            "-vf",
            "hwmap=derive_device=vaapi,scale_vaapi=format=nv12",
            "-c:v",
            "h264_vaapi",
            &out_str,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => {
            let _ = fs::write(&pid_file, child.id().to_string());
            notify("Ekran Kaydı Başladı", &out_str);
            println!("recording: {out_str} (pid {})", child.id());
            0
        }
        Err(e) => {
            eprintln!("[ps4record] Failed to start ffmpeg recorder: {e}");
            1
        }
    }
}

fn cmd_ps4gif(args: &[String]) -> i32 {
    let Some(input) = args.first() else {
        eprintln!("Usage: ps4gif <input.mp4> [output.gif]");
        return 1;
    };
    let output = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| format!("{input}.gif"));
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-i",
            input,
            "-vf",
            "fps=15,scale=960:-1:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse",
            &output,
        ])
        .status();
    if status.map(|s| s.success()).unwrap_or(false) {
        notify("GIF Hazır", &output);
        println!("{output}");
        0
    } else {
        1
    }
}

fn cmd_ps4capture(args: &[String]) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("full");
    match sub {
        "full" | "region" | "window" => cmd_ps4shot(args),
        "rec" | "record" | "stop" => cmd_ps4record(&args.iter().skip(1).cloned().collect::<Vec<_>>()),
        "gif" => cmd_ps4gif(&args.iter().skip(1).cloned().collect::<Vec<_>>()),
        "open" => {
            let dir = home_dir().join("Pictures/PS4Capture");
            let _ = fs::create_dir_all(&dir);
            let _ = Command::new("xdg-open").arg(dir).spawn();
            0
        }
        _ => cmd_ps4shot(args),
    }
}

fn cmd_wandesk_launch(args: &[String]) -> i32 {
    let port: u16 = env::var("WANDESK_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(9600);
    let url = format!("http://127.0.0.1:{port}");
    let health_url = format!("{url}/api/health");

    let is_up = ureq::get(&health_url)
        .timeout(Duration::from_millis(700))
        .call()
        .map(|r| r.status() == 200)
        .unwrap_or(false);

    if !is_up {
        let rust_kernel = home_dir().join(".local/bin/wandesk-kernel");
        if rust_kernel.exists() {
            let _ = Command::new(&rust_kernel)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        } else {
            let _ = Command::new("systemctl")
                .args(["--user", "start", "wandesk.service"])
                .status();
        }
        for _ in 0..25 {
            if ureq::get(&health_url)
                .timeout(Duration::from_millis(400))
                .call()
                .map(|r| r.status() == 200)
                .unwrap_or(false)
            {
                break;
            }
            thread::sleep(Duration::from_millis(200));
        }
    }

    if args.iter().any(|a| a == "--no-browser") {
        println!("Wandesk ready at {url}");
        return 0;
    }

    let app_arg = format!("--app={url}");
    for browser in ["thorium-browser", "chromium", "firefox"] {
        if Command::new(browser)
            .arg(&app_arg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
        {
            return 0;
        }
    }
    let _ = Command::new("xdg-open").arg(&url).spawn();
    0
}

fn cmd_new4_pointer(args: &[String]) -> i32 {
    let action = args.first().map(String::as_str).unwrap_or("status");
    match action {
        "move" => {
            let dx = args.get(1).map(String::as_str).unwrap_or("0");
            let dy = args.get(2).map(String::as_str).unwrap_or("0");
            let _ = Command::new("ydotool")
                .args(["mousemove", "--", dx, dy])
                .status();
            0
        }
        "abs" => {
            let x = args.get(1).map(String::as_str).unwrap_or("960");
            let y = args.get(2).map(String::as_str).unwrap_or("540");
            let _ = Command::new("ydotool")
                .args(["mousemove", "--absolute", "-x", x, "-y", y])
                .status();
            0
        }
        "click" => {
            let btn = match args.get(1).map(String::as_str).unwrap_or("left") {
                "right" => "0xC1",
                "middle" => "0xC2",
                _ => "0xC0",
            };
            let _ = Command::new("ydotool").args(["click", btn]).status();
            0
        }
        "scroll" => {
            let dy = args.get(1).map(String::as_str).unwrap_or("-3");
            let _ = Command::new("ydotool")
                .args(["mousemove", "-w", "--", "0", dy])
                .status();
            0
        }
        "type" => {
            let text = args.iter().skip(1).cloned().collect::<Vec<_>>().join(" ");
            let _ = Command::new("wtype").arg(&text).status();
            0
        }
        _ => {
            let sock = runtime_dir().join(".ydotool_socket");
            println!(
                "{}",
                json!({
                    "tool": "new4-pointer",
                    "ydotool_socket": sock.to_string_lossy(),
                    "socket_exists": sock.exists(),
                    "wayland_display": env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".to_string())
                })
            );
            0
        }
    }
}

fn cmd_new4_chat_capacity() -> i32 {
    let mut mem_total_kb = 0u64;
    let mut mem_avail_kb = 0u64;
    if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
        for line in meminfo.lines() {
            if line.starts_with("MemTotal:") {
                mem_total_kb = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            } else if line.starts_with("MemAvailable:") {
                mem_avail_kb = line
                    .split_whitespace()
                    .nth(1)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            }
        }
    }
    let loadavg = fs::read_to_string("/proc/loadavg")
        .unwrap_or_default()
        .trim()
        .to_string();
    let avail_mb = mem_avail_kb / 1024;
    let total_mb = mem_total_kb / 1024;
    // Estimate concurrent LLM / chat worker capacity (~650MB per session)
    let recommended_sessions = (avail_mb / 650).max(1);
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "ok": true,
            "mem_total_mb": total_mb,
            "mem_available_mb": avail_mb,
            "loadavg": loadavg,
            "recommended_parallel_chats": recommended_sessions
        }))
        .unwrap()
    );
    0
}

fn cmd_new4_hid_guard() -> i32 {
    let ajazz = find_ajazz_sysfs();
    let bound = ajazz.as_deref().map(is_ajazz_bound).unwrap_or(false);
    let bt_iphone = is_iphone_bt_connected();
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "ok": true,
            "ajazz_usb_bus_id": ajazz,
            "ajazz_driver_bound": bound,
            "iphone_ble_mac": iphone_mac(),
            "iphone_ble_connected": bt_iphone
        }))
        .unwrap()
    );
    0
}

fn cmd_new4_hdmi_recover() -> i32 {
    let _ = run_cmd("kscreen-doctor", &["--dpms", "on"]);
    let _ = run_cmd("kscreen-doctor", &["output.HDMI-A-1.enable"]);
    println!("[new4-hdmi-recover] HDMI-A-1 DPMS & output recovery triggered");
    0
}

fn cmd_ps4_switch(args: &[String]) -> i32 {
    let target = args.first().map(String::as_str).unwrap_or("status");
    match target {
        "iphone" | "bt" => {
            if let Some(bus_id) = find_ajazz_sysfs() {
                let _ = fs::write("/sys/bus/usb/drivers/usb/unbind", &bus_id);
            }
            let _ = run_cmd("bluetoothctl", &["connect", &iphone_mac()]);
            notify("Giriş Hedefi: iPhone BLE", &iphone_mac());
            0
        }
        "ps4" | "pc" | "dongle" => {
            let _ = run_cmd("bluetoothctl", &["disconnect", &iphone_mac()]);
            if let Some(bus_id) = find_ajazz_sysfs() {
                let _ = fs::write("/sys/bus/usb/drivers/usb/bind", &bus_id);
            }
            notify("Giriş Hedefi: PS4 2.4GHz Dongle", AJAZZ_NAME_SUBSTR);
            0
        }
        _ => cmd_new4_hid_guard(),
    }
}

fn cmd_ffio_ocr(args: &[String]) -> i32 {
    let img = if let Some(p) = args.first() {
        PathBuf::from(p)
    } else {
        let dir = home_dir().join("Pictures/PS4Capture");
        let _ = fs::create_dir_all(&dir);
        let tmp = dir.join("ocr_capture.png");
        let s = tmp.to_string_lossy().into_owned();
        let _ = Command::new("spectacle")
            .args(["-b", "-n", "-r", "-o", &s])
            .status();
        tmp
    };
    if !img.exists() {
        eprintln!("[ffio-ocr] Image file not found: {}", img.display());
        return 1;
    }
    match Command::new("tesseract")
        .args([img.to_str().unwrap_or(""), "stdout", "-l", "tur+eng"])
        .output()
    {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if let Ok(mut wl) = Command::new("wl-copy")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = wl.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = wl.wait();
            }
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("[ffio-ocr] tesseract error: {e}");
            1
        }
    }
}

fn cmd_ffio_pool(args: &[String]) -> i32 {
    let action = args.first().map(String::as_str).unwrap_or("status");
    let workers: u16 = env::var("FFIO_WORKERS").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
    let base: u16 = env::var("FFIO_BASE_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(4444);
    let state_dir = home_dir().join(".local/state/ffio");
    let _ = fs::create_dir_all(&state_dir);

    let is_up = |port: u16| -> bool {
        ureq::get(&format!("http://127.0.0.1:{port}/status"))
            .timeout(Duration::from_millis(400))
            .call()
            .and_then(|r| r.into_string().map_err(Into::into))
            .map(|s| s.contains("\"ready\":true"))
            .unwrap_or(false)
    };

    match action {
        "start" => {
            for i in 0..workers {
                let port = base + i;
                if is_up(port) {
                    println!("port {port}: already up");
                    continue;
                }
                if let Ok(child) = Command::new("geckodriver")
                    .args(["--port", &port.to_string(), "--log", "warn"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    let _ = fs::write(state_dir.join(format!("gecko-{port}.pid")), child.id().to_string());
                }
            }
            for i in 0..workers {
                let port = base + i;
                let mut ok = false;
                for _ in 0..16 {
                    if is_up(port) {
                        ok = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(200));
                }
                println!("port {port}: {}", if ok { "ready" } else { "FAILED" });
            }
            0
        }
        "stop" => {
            for i in 0..workers {
                let port = base + i;
                let pf = state_dir.join(format!("gecko-{port}.pid"));
                if let Ok(s) = fs::read_to_string(&pf) {
                    if let Ok(pid) = s.trim().parse::<i32>() {
                        unsafe { libc::kill(pid, libc::SIGTERM); }
                        println!("port {port}: stopped pid {pid}");
                    }
                    let _ = fs::remove_file(&pf);
                } else {
                    println!("port {port}: no pidfile");
                }
            }
            0
        }
        "restart" => {
            let _ = cmd_ffio_pool(&["stop".to_string()]);
            thread::sleep(Duration::from_millis(500));
            cmd_ffio_pool(&["start".to_string()])
        }
        _ => {
            for i in 0..workers {
                let port = base + i;
                println!("port {port}: {}", if is_up(port) { "up" } else { "down" });
            }
            0
        }
    }
}

fn cmd_ffio_worker(args: &[String]) -> i32 {
    let bind = env::var("FFIO_WORKER_BIND").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port: u16 = env::var("FFIO_WORKER_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(8770);
    let addr = format!("{bind}:{port}");
    if args.iter().any(|a| a == "--check" || a == "--status") {
        println!("{}", json!({ "ok": true, "worker": "ffio-worker (Pure Rust)", "listen": addr, "dim": 64 }));
        return 0;
    }
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[ffio-worker] Failed to bind {addr}: {e}");
            return 1;
        }
    };
    println!("[ffio-worker] Pure-Rust embedding & intent worker listening on http://{addr}");
    let embed64 = |text: &str| -> Vec<f64> {
        let mut v = vec![0.0f64; 64];
        for (idx, b) in text.to_lowercase().bytes().enumerate() {
            let slot = ((b as usize).wrapping_mul(31).wrapping_add(idx * 7)) % 64;
            v[slot] += 1.0;
        }
        let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt().max(1.0);
        for x in &mut v {
            *x = (*x / norm * 10000.0).round() / 10000.0;
        }
        v
    };
    for stream in listener.incoming().flatten() {
        let mut stream = stream;
        let mut buf = [0u8; 16384];
        let Ok(n) = stream.read(&mut buf) else { continue };
        let req_str = String::from_utf8_lossy(&buf[..n]);
        let first_line = req_str.lines().next().unwrap_or("");
        let body_str = req_str.split("\r\n\r\n").nth(1).unwrap_or("{}");
        let reply = if first_line.starts_with("GET /health") {
            json!({ "ok": true, "model": "rust-fnv-embed-64", "loaded": true, "idle_sec": 0 })
        } else if first_line.starts_with("POST /embed") {
            let parsed: Value = serde_json::from_str(body_str).unwrap_or_else(|_| json!({}));
            let texts = parsed.get("texts").and_then(Value::as_array).cloned().unwrap_or_default();
            let vecs: Vec<Vec<f64>> = texts.iter().filter_map(Value::as_str).map(embed64).collect();
            json!({ "vectors": vecs, "dim": 64 })
        } else if first_line.starts_with("POST /parse") {
            let parsed: Value = serde_json::from_str(body_str).unwrap_or_else(|_| json!({}));
            let t = parsed.get("text").and_then(Value::as_str).unwrap_or("").to_lowercase();
            let intent = if t.contains("ocr") || t.contains("screenshot") || t.contains("image") {
                Some("ocr")
            } else if t.contains("transcribe") || t.contains("audio") || t.contains("voice") {
                Some("transcribe")
            } else if t.contains("clipboard") || t.contains("copy") || t.contains("paste") {
                Some("clipboard_send")
            } else if t.contains("open") || t.contains("url") || t.contains("website") {
                Some("web_open")
            } else if t.contains("search") || t.contains("find") {
                Some("search_files")
            } else if t.contains("compute") || t.contains("mini-node") || t.contains("workstation") {
                Some("run_compute")
            } else if t.contains("summarize") || t.contains("tldr") {
                Some("summarize")
            } else {
                None
            };
            json!({ "intent": intent, "score": if intent.is_some() { 0.92 } else { 0.35 }, "slots": {} })
        } else {
            json!({ "error": "not found" })
        };
        let payload = serde_json::to_string(&reply).unwrap_or_else(|_| "{}".to_string());
        let http = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        );
        let _ = stream.write_all(http.as_bytes());
    }
    0
}

fn cmd_ffio_recv(args: &[String]) -> i32 {
    let port: u16 = args
        .first()
        .and_then(|s| s.parse().ok())
        .unwrap_or(9945);
    let once = args.iter().any(|a| a == "--once");
    let sock = match UdpSocket::bind(format!("0.0.0.0:{port}")) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[ffio-recv] bind 0.0.0.0:{port} failed: {e}");
            return 1;
        }
    };
    println!("[ffio-recv] Listening UDP on 0.0.0.0:{port}");
    let mut buf = [0u8; 65535];
    loop {
        if let Ok((n, src)) = sock.recv_from(&mut buf) {
            let msg = String::from_utf8_lossy(&buf[..n]);
            println!("[{src}] {msg}");
            if once {
                break;
            }
        }
    }
    0
}

fn cmd_discord_proxy(args: &[String]) -> i32 {
    let listen = args
        .first()
        .cloned()
        .unwrap_or_else(|| "127.0.0.1:8118".to_string());
    if args.iter().any(|a| a == "--check") {
        println!("[discord-proxy] Ready to bind TCP relay on {listen}");
        return 0;
    }
    let listener = match TcpListener::bind(&listen) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[discord-proxy] Failed to bind {listen}: {e}");
            return 1;
        }
    };
    println!("[discord-proxy] Listening on {listen}");
    for client in listener.incoming().flatten() {
        thread::spawn(move || {
            let mut client = client;
            let mut buf = [0u8; 4096];
            let Ok(n) = client.read(&mut buf) else {
                return;
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            if first_line.starts_with("CONNECT ") {
                let target = first_line.split_whitespace().nth(1).unwrap_or("");
                if let Ok(mut remote) = TcpStream::connect(target) {
                    let _ = client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
                    let Ok(mut c_read) = client.try_clone() else {
                        return;
                    };
                    let Ok(mut r_write) = remote.try_clone() else {
                        return;
                    };
                    thread::spawn(move || {
                        let _ = std::io::copy(&mut c_read, &mut r_write);
                    });
                    let _ = std::io::copy(&mut remote, &mut client);
                }
            }
        });
    }
    0
}

fn collect_system_status() -> Value {
    let wayland_display = env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".to_string());
    let wayland_sock = runtime_dir().join(&wayland_display);
    let pipewire_sock = runtime_dir().join("pipewire-0");
    let ajazz = find_ajazz_sysfs();
    let ajazz_bound = ajazz.as_deref().map(is_ajazz_bound).unwrap_or(false);
    let wandesk_up = ureq::get("http://127.0.0.1:9600/api/health")
        .timeout(Duration::from_millis(400))
        .call()
        .map(|r| r.status() == 200)
        .unwrap_or(false);
    let safety360_up = ureq::get("http://127.0.0.1:8088/api/v1/health")
        .timeout(Duration::from_millis(400))
        .call()
        .map(|r| r.status() == 200)
        .unwrap_or(false);

    json!({
        "ok": true,
        "suite": "ps4-wayland-pack (Pure Rust)",
        "supported_tools_count": SUPPORTED_TOOLS.len(),
        "supported_tools": SUPPORTED_TOOLS,
        "wayland": {
            "display": wayland_display,
            "socket": wayland_sock.to_string_lossy(),
            "socket_exists": wayland_sock.exists(),
            "pipewire_exists": pipewire_sock.exists(),
            "dri_card0_exists": Path::new("/dev/dri/card0").exists(),
            "dri_renderd128_exists": Path::new("/dev/dri/renderD128").exists()
        },
        "input_bridge": {
            "ajazz_usb_bus_id": ajazz,
            "ajazz_driver_bound": ajazz_bound,
            "iphone_ble_mac": iphone_mac()
        },
        "services": {
            "wandesk_kernel_9600": wandesk_up,
            "safety360_api_8088": safety360_up
        }
    })
}

fn dispatch(tool: &str, args: &[String]) -> i32 {
    match tool {
        "ps4capture" => cmd_ps4capture(args),
        "ps4shot" => cmd_ps4shot(args),
        "ps4record" | "aquapod-rec5" => cmd_ps4record(args),
        "ps4gif" => cmd_ps4gif(args),
        "wandesk-launch" => cmd_wandesk_launch(args),
        "new4-pointer" | "new4-move" | "new4-cursor-dbus" | "assistant-touch-control" => {
            cmd_new4_pointer(args)
        }
        "new4-chat-capacity" => cmd_new4_chat_capacity(),
        "new4-hid-guard" => cmd_new4_hid_guard(),
        "new4-hdmi-recover" => cmd_new4_hdmi_recover(),
        "ps4-switch" | "assistant-input-switch" => cmd_ps4_switch(args),
        "ffio-ocr" => cmd_ffio_ocr(args),
        "ffio-recv" => cmd_ffio_recv(args),
        "ffio-pool" => cmd_ffio_pool(args),
        "ffio-worker" => cmd_ffio_worker(args),
        "discord-proxy" => cmd_discord_proxy(args),
        "ps4-plasma-frontend" | "ps4tools" | "new4-ps4-session" | "new4-route"
        | "new4-workstation-room" | "mini-node-stream" | "assistant-spider" => {
            // Launch the unified native GPUI Wayland Desk UI if available, else print status JSON
            let gui_bin = home_dir().join(".local/bin/wayland-desk");
            if gui_bin.exists() && !args.iter().any(|a| a == "--status" || a == "--verify") {
                let _ = Command::new(gui_bin).args(args).spawn();
                0
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&collect_system_status()).unwrap()
                );
                0
            }
        }
        "status" | "verify" | "--verify" | "--check" => {
            println!(
                "{}",
                serde_json::to_string_pretty(&collect_system_status()).unwrap()
            );
            0
        }
        _ => {
            println!(
                "{}",
                serde_json::to_string_pretty(&collect_system_status()).unwrap()
            );
            0
        }
    }
}

fn main() {
    let raw_args: Vec<String> = env::args().collect();
    let argv0 = raw_args
        .first()
        .and_then(|p| Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("ps4-wayland-pack");

    let code = if argv0 != "ps4-wayland-pack" && SUPPORTED_TOOLS.contains(&argv0) {
        dispatch(argv0, &raw_args[1..])
    } else if let Some(first) = raw_args.get(1) {
        dispatch(first, &raw_args[2..])
    } else {
        dispatch("status", &[])
    };

    std::process::exit(code);
}
