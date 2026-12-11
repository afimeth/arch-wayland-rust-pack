//! Network zones for the whole Linux system (not only the browser).
//!   ps4ctl net            audit every TCP listener: loopback / tailnet / lan / ALL interfaces
//!   ps4ctl net --check    same, exit 1 if a listener is open on all interfaces and not allowed
//!   ps4ctl net init       create the separate rootless podman networks (ps4-intranet is --internal)
//! Zone policy for managed units is applied by `ps4ctl up` through systemd IPAddressAllow/Deny.

use std::fs;
use std::process::{Command, ExitCode};

/// systemd properties for a unit's `net` zone. "internet" = unrestricted.
pub fn ip_props(zone: &str) -> Vec<String> {
    let deny = |allow: &[&str]| {
        let mut v = vec!["-p".to_string(), "IPAddressDeny=any".to_string()];
        for a in allow {
            v.push("-p".into());
            v.push(format!("IPAddressAllow={a}"));
        }
        v
    };
    match zone {
        "none" => deny(&[]),
        "loopback" => deny(&["localhost"]),
        // loopback + RFC1918 + CGNAT (Tailscale 100.64/10) + link-local
        "intranet" => deny(&["localhost", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10", "169.254.0.0/16"]),
        _ => vec![],
    }
}

fn allowed_ports() -> Vec<u16> {
    let p = format!("{}/.config/ps4ctl/net.json", std::env::var("HOME").unwrap_or_default());
    if let Ok(s) = fs::read_to_string(p) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
            if let Some(a) = v.get("allow_all_interfaces").and_then(|x| x.as_array()) {
                return a.iter().filter_map(|x| x.as_u64().map(|n| n as u16)).collect();
            }
        }
    }
    vec![22] // sshd: owner decided to leave SSH as is
}

fn zone_of(addr: &str) -> &'static str {
    let a = addr.trim_start_matches('[').trim_end_matches(']');
    if a == "127.0.0.1" || a == "::1" || a.starts_with("127.") {
        "loopback"
    } else if a == "0.0.0.0" || a == "::" || a == "*" {
        "ALL"
    } else if let Some(rest) = a.strip_prefix("100.") {
        let second: u8 = rest.split('.').next().and_then(|x| x.parse().ok()).unwrap_or(0);
        if (64..=127).contains(&second) { "tailnet" } else { "other" }
    } else if a.starts_with("10.") || a.starts_with("192.168.") || a.starts_with("172.") {
        "lan"
    } else {
        "other"
    }
}

pub fn audit(check: bool) -> ExitCode {
    let out = match Command::new("ss").args(["-tlnHp"]).output() {
        Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned(),
        Err(e) => {
            eprintln!("ss not runnable: {e}");
            return ExitCode::from(127);
        }
    };
    let allow = allowed_ports();
    let mut seen = std::collections::BTreeSet::new();
    let mut bad = 0;
    println!("{:<9} {:<22} {:<6} PROCESS", "ZONE", "LISTEN", "ALLOWED");
    for l in out.lines() {
        let c: Vec<&str> = l.split_whitespace().collect();
        if c.len() < 4 {
            continue;
        }
        let local = c[3];
        let (addr, port) = local.rsplit_once(':').unwrap_or((local, "0"));
        let port: u16 = port.parse().unwrap_or(0);
        if !seen.insert((addr.to_string(), port)) {
            continue;
        }
        let zone = zone_of(addr);
        let proc_ = c.get(5).map(|s| s.trim_start_matches("users:((\"").split('"').next().unwrap_or("")).unwrap_or("-");
        let ok = zone != "ALL" || allow.contains(&port);
        if !ok {
            bad += 1;
        }
        println!("{zone:<9} {local:<22} {:<6} {proc_}", if ok { "yes" } else { "NO" });
    }
    println!("all-interface listeners allowed by ~/.config/ps4ctl/net.json: {allow:?}; violations: {bad}");
    if check && bad > 0 { ExitCode::from(1) } else { ExitCode::SUCCESS }
}

pub fn init() -> ExitCode {
    for (name, internal) in [("ps4-intranet", true), ("ps4-internet", false)] {
        let exists = Command::new("podman").args(["network", "exists", name]).status().map(|s| s.success()).unwrap_or(false);
        if exists {
            println!("{name}: exists");
            continue;
        }
        let mut c = Command::new("podman");
        c.args(["network", "create"]);
        if internal {
            c.arg("--internal");
        }
        c.arg(name);
        match c.status() {
            Ok(s) if s.success() => println!("{name}: created{}", if internal { " (internal: no route out)" } else { "" }),
            _ => {
                eprintln!("{name}: create failed");
                return ExitCode::from(1);
            }
        }
    }
    ExitCode::SUCCESS
}

/// Quiet variant for CI: true when no listener violates the policy.
pub fn audit_quiet() -> bool {
    let out = Command::new("ss").args(["-tlnH"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let allow = allowed_ports();
    out.lines().all(|l| {
        let c: Vec<&str> = l.split_whitespace().collect();
        if c.len() < 4 {
            return true;
        }
        let (addr, port) = c[3].rsplit_once(':').unwrap_or((c[3], "0"));
        zone_of(addr) != "ALL" || allow.contains(&port.parse().unwrap_or(0))
    })
}
