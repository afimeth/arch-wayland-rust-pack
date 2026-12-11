//! `ps4ctl tune [status|apply|reset]`: session resource policy for the desktop user session.
//! Runtime-only systemd properties (lost at logout, no files changed):
//!   - interactive apps beat dev/build work: Konsole scope (coding agents, builds) gets CPUWeight 50
//!   - Firefox gets MemoryHigh 1800M: it is reclaimed/throttled before the shell is squeezed
//! session.slice (KWin/Plasma: CPUWeight 200, MemoryLow 768M) is already tuned and left alone.

use std::process::{Command, ExitCode};

fn sctl(args: &[&str]) -> String {
    Command::new("systemctl").arg("--user").args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

fn units(pattern: &str) -> Vec<String> {
    sctl(&["list-units", "--all", "--plain", "--no-legend", pattern]).lines().filter_map(|l| l.split_whitespace().next().map(String::from)).collect()
}

/// (unit glob, property to set, value applied, value restored)
const POLICY: &[(&str, &str, &str, &str)] = &[
    ("app-org.kde.konsole-*.scope", "CPUWeight", "50", "100"),
    ("app-firefox@*.service", "MemoryHigh", "1800M", "infinity"),
];

pub fn run(mode: &str) -> ExitCode {
    let mut touched = 0;
    for (glob, prop, on, off) in POLICY {
        for u in units(glob) {
            match mode {
                "status" => println!("{u:<62} {prop}={}", sctl(&["show", "-p", prop, "--value", &u])),
                m => {
                    let v = if m == "reset" { off } else { on };
                    let ok = Command::new("systemctl").args(["--user", "set-property", "--runtime", &u, &format!("{prop}={v}")]).status().map(|s| s.success()).unwrap_or(false);
                    println!("{} {u} {prop}={v}", if ok { "ok  " } else { "FAIL" });
                    touched += 1;
                }
            }
        }
    }
    if mode != "status" && touched == 0 {
        println!("no matching units running");
    }
    ExitCode::SUCCESS
}
