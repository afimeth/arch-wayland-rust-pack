//! On-demand orchestration: a registry of units (your packs and tools), started as
//! transient systemd --user services with a CPU cluster, memory cap and optional TTL
//! ("hibernate when the time is up"). One entry point for local use, SSH and the tailnet:
//!   ps4ctl list | ps | up <unit> [ttl_s] | down <unit> | pipeline <name> up|down | init

use serde::Deserialize;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

#[derive(Deserialize, Clone)]
pub struct Unit {
    pub desc: String,
    /// Existing systemd --user unit to drive instead of a transient one.
    #[serde(default)]
    pub systemd_unit: Option<String>,
    #[serde(default)]
    pub cmd: Vec<String>,
    /// "A" = UI cluster cpus 0-3, "B" = build/background cluster cpus 4-7, "any".
    #[serde(default = "any")]
    pub cluster: String,
    #[serde(default)]
    pub mem_max_mb: Option<u64>,
    #[serde(default)]
    pub ttl_s: Option<u64>,
    #[serde(default)]
    pub port: Option<u16>,
    /// Variables copied from the caller's environment (e.g. WAYLAND_DISPLAY).
    #[serde(default)]
    pub pass_env: Vec<String>,
    /// Network zone: "none" | "loopback" | "intranet" | "internet" (default, unrestricted).
    #[serde(default)]
    pub net: Option<String>,
    #[serde(default)]
    pub note: String,
}

fn any() -> String {
    "any".into()
}

#[derive(Deserialize)]
pub struct Registry {
    pub units: BTreeMap<String, Unit>,
    #[serde(default)]
    pub pipelines: BTreeMap<String, Vec<String>>,
}

fn reg_path() -> PathBuf {
    PathBuf::from(env::var("HOME").unwrap_or_default()).join(".config/ps4ctl/units.json")
}

const DEFAULT: &str = r#"{
  "units": {
    "wandesk":    { "desc": "Wandesk AI kernel (Rust)", "systemd_unit": "wandesk-ps4.service", "port": 9600, "cluster": "A" },
    "safety360":  { "desc": "Safety360 API", "cmd": ["/home/user/.local/bin/safety360-api"], "port": 8088, "cluster": "B", "mem_max_mb": 400 },
    "fdm":        { "desc": "Orkestral FDM engine", "cmd": ["/home/user/.local/bin/fdm-engine", "--port", "8787", "--web-root", "/home/user/Projects/orkestral-fdm/web"], "port": 8787, "cluster": "B", "mem_max_mb": 300,
                    "note": "fdm-engine binds 0.0.0.0 (all interfaces), not tailnet-only" },
    "desk":       { "desc": "Wayland Rust desk", "cmd": ["/home/user/.local/bin/wayland-desk"], "cluster": "A", "mem_max_mb": 300, "pass_env": ["WAYLAND_DISPLAY", "XDG_RUNTIME_DIR"] },
    "selftest":   { "desc": "harmless 30 s sleep to test the orchestrator", "cmd": ["/usr/bin/sleep", "30"], "cluster": "B", "mem_max_mb": 20, "ttl_s": 20 }
  },
  "pipelines": {
    "flight": ["safety360", "fdm"],
    "desk":   ["wandesk", "desk"]
  }
}
"#;

pub fn init() -> ExitCode {
    let p = reg_path();
    if p.exists() {
        println!("exists: {} (not overwritten)", p.display());
        return ExitCode::SUCCESS;
    }
    if let Some(d) = p.parent() {
        let _ = fs::create_dir_all(d);
    }
    match fs::write(&p, DEFAULT) {
        Ok(_) => {
            println!("wrote {}", p.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cannot write {}: {e}", p.display());
            ExitCode::from(1)
        }
    }
}

fn load() -> Result<Registry, String> {
    let p = reg_path();
    let s = fs::read_to_string(&p).map_err(|e| format!("{}: {e} (run `ps4ctl init`)", p.display()))?;
    serde_json::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))
}

fn unit_name(name: &str, u: &Unit) -> String {
    u.systemd_unit.clone().unwrap_or_else(|| format!("ps4ctl-{name}.service"))
}

fn sctl(args: &[&str]) -> (bool, String) {
    match Command::new("systemctl").arg("--user").args(args).output() {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).trim().to_string()),
        Err(e) => (false, e.to_string()),
    }
}

fn port_open(port: u16) -> bool {
    let a: SocketAddr = ([127, 0, 0, 1], port).into();
    TcpStream::connect_timeout(&a, Duration::from_millis(200)).is_ok()
}

fn state(name: &str, u: &Unit) -> &'static str {
    let (_, s) = sctl(&["is-active", &unit_name(name, u)]);
    if s == "active" {
        "active"
    } else if u.port.map(port_open).unwrap_or(false) {
        "external" // something else (not managed by ps4ctl) already serves the port
    } else {
        "inactive"
    }
}

pub fn list() -> ExitCode {
    match load() {
        Ok(r) => {
            for (n, u) in &r.units {
                println!("{n:<10} cluster {:<3} port {:<6} {}", u.cluster, u.port.map(|p| p.to_string()).unwrap_or("-".into()), u.desc);
                if !u.note.is_empty() {
                    println!("{:<10} note: {}", "", u.note);
                }
            }
            for (n, v) in &r.pipelines {
                println!("pipeline {n}: {}", v.join(" -> "));
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

pub fn ps() -> ExitCode {
    let r = match load() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    println!("{:<10} {:<9} {:>9}  {}", "UNIT", "STATE", "MEM MiB", "SYSTEMD UNIT");
    for (n, u) in &r.units {
        let un = unit_name(n, u);
        let st = state(n, u);
        let (_, mem) = sctl(&["show", "-p", "MemoryCurrent", "--value", &un]);
        let mem = mem.parse::<u64>().map(|b| (b / 1024 / 1024).to_string()).unwrap_or("-".into());
        println!("{n:<10} {st:<9} {mem:>9}  {un}");
    }
    ExitCode::SUCCESS
}

pub fn up(name: &str, ttl: Option<u64>) -> ExitCode {
    let r = match load() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let Some(u) = r.units.get(name) else {
        eprintln!("unknown unit '{name}' (see `ps4ctl list`)");
        return ExitCode::from(2);
    };
    match state(name, u) {
        "active" => {
            println!("{name}: already active");
            return ExitCode::SUCCESS;
        }
        "external" => {
            eprintln!("{name}: port {} is already served by a process ps4ctl does not manage; not starting a second copy", u.port.unwrap_or(0));
            return ExitCode::from(3);
        }
        _ => {}
    }
    if let Some(sd) = &u.systemd_unit {
        let (ok, out) = sctl(&["start", sd]);
        if !ok {
            eprintln!("{name}: start failed: {out}");
            return ExitCode::from(1);
        }
    } else {
        if u.cmd.is_empty() || !std::path::Path::new(&u.cmd[0]).exists() {
            eprintln!("{name}: command missing: {:?}", u.cmd.first());
            return ExitCode::from(1);
        }
        let mut c = Command::new("systemd-run");
        c.args(["--user", "--collect", "--quiet", "--unit"]).arg(format!("ps4ctl-{name}"));
        match u.cluster.as_str() {
            "A" => {
                c.args(["-p", "CPUAffinity=0-3"]);
            }
            "B" => {
                c.args(["-p", "CPUAffinity=4-7", "-p", "Nice=10", "-p", "IOSchedulingClass=idle"]);
            }
            _ => {}
        }
        if let Some(z) = &u.net {
            c.args(crate::net::ip_props(z));
        }
        if let Some(m) = u.mem_max_mb {
            c.args(["-p", &format!("MemoryMax={m}M")]);
        }
        if let Some(t) = ttl.or(u.ttl_s) {
            c.args(["-p", &format!("RuntimeMaxSec={t}")]);
        }
        for v in &u.pass_env {
            if env::var(v).is_ok() {
                c.args(["-E", v]);
            }
        }
        c.arg("--").args(&u.cmd);
        match c.status() {
            Ok(s) if s.success() => {}
            Ok(s) => {
                eprintln!("{name}: systemd-run failed ({s})");
                return ExitCode::from(1);
            }
            Err(e) => {
                eprintln!("{name}: {e}");
                return ExitCode::from(1);
            }
        }
    }
    if let Some(p) = u.port {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(15) {
            if port_open(p) {
                println!("{name}: up, port {p} ready in {:.1}s", t0.elapsed().as_secs_f32());
                return ExitCode::SUCCESS;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        eprintln!("{name}: started but port {p} not ready after 15 s");
        return ExitCode::from(1);
    }
    println!("{name}: up");
    ExitCode::SUCCESS
}

pub fn down(name: &str) -> ExitCode {
    let r = match load() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let Some(u) = r.units.get(name) else {
        eprintln!("unknown unit '{name}'");
        return ExitCode::from(2);
    };
    let un = unit_name(name, u);
    let (ok, out) = sctl(&["stop", &un]);
    if ok {
        println!("{name}: stopped");
        ExitCode::SUCCESS
    } else {
        eprintln!("{name}: {out}");
        ExitCode::from(1)
    }
}

pub fn pipeline(name: &str, action: &str) -> ExitCode {
    let r = match load() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let Some(seq) = r.pipelines.get(name) else {
        eprintln!("unknown pipeline '{name}'");
        return ExitCode::from(2);
    };
    let mut worst = 0u8;
    let order: Vec<&String> = if action == "down" { seq.iter().rev().collect() } else { seq.iter().collect() };
    for u in order {
        let code = if action == "down" { down(u) } else { up(u, None) };
        if code != ExitCode::SUCCESS {
            worst = 1;
            if action != "down" {
                eprintln!("pipeline {name}: stopping at '{u}'");
                break;
            }
        }
    }
    ExitCode::from(worst)
}
