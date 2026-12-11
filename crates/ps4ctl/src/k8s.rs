//! `ps4ctl k8s [--on mini-node|workstation] up|down|status|kubectl <args>`: drive an on-demand k3s on
//! a remote Windows/WSL node (mini-node by default, or workstation) over SSH. This console stays a thin client: nothing Kubernetes runs or is installed here.
//! The SSH host aliases `mini-node` / `workstation` are expected in `~/.ssh/config`; the WSL distro is taken from
//! `PS4CTL_WSL_DISTRO` (default: the WSL default distro).
//! The script is fed on stdin to `wsl bash -s` (avoids PowerShell quoting).

use std::io::Write;
use std::process::{Command, ExitCode, Stdio};

/// (ssh host, remote command) per target. Both hosts land in Windows, so WSL is entered explicitly.
fn target(name: &str) -> Option<(&'static str, String)> {
    let cmd = match std::env::var("PS4CTL_WSL_DISTRO") {
        Ok(d) if !d.is_empty() => format!("wsl -d {d} -e bash -s"),
        _ => "wsl -e bash -s".to_string(),
    };
    match name {
        "mini-node" => Some(("mini-node", cmd)),
        "workstation" => Some(("workstation", cmd)),
        _ => None,
    }
}

pub(crate) fn remote(host: &str, cmd: &str, script: &str) -> ExitCode {
    let mut child = match Command::new("ssh")
        .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", host, cmd])
        .stdin(Stdio::piped())
        .stderr(Stdio::null()) // ssh prints a post-quantum warning banner on stderr
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ssh not runnable: {e}");
            return ExitCode::from(127);
        }
    };
    if let Some(mut si) = child.stdin.take() {
        let _ = si.write_all(script.as_bytes());
    }
    match child.wait() {
        Ok(s) => ExitCode::from(s.code().unwrap_or(1) as u8),
        Err(_) => ExitCode::from(1),
    }
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn run(all: &[String]) -> ExitCode {
    // Pull `--on <target>` out of the arguments (default: mini-node).
    let mut tgt = "mini-node".to_string();
    let mut args: Vec<String> = Vec::new();
    let mut it = all.iter();
    while let Some(a) = it.next() {
        if a == "--on" {
            if let Some(t) = it.next() {
                tgt = t.clone();
            }
        } else {
            args.push(a.clone());
        }
    }
    let Some((host, cmd)) = target(&tgt) else {
        eprintln!("unknown target '{tgt}' (mini-node | workstation)");
        return ExitCode::from(2);
    };
    let remote = |script: &str| remote(host, &cmd, script);
    match args.first().map(String::as_str) {
        Some("up") => remote(
            "sudo systemctl start k3s; for i in $(seq 1 60); do sudo k3s kubectl get nodes 2>/dev/null | grep -q ' Ready' && break; sleep 2; done; sudo k3s kubectl get nodes\n",
        ),
        // KillMode=process leaves containerd shims behind, so stop them too to give the RAM back.
        Some("down") => remote(
            "sudo systemctl stop k3s; sudo pkill -f containerd-shim; sleep 1; echo \"k3s: $(systemctl is-active k3s)\"; free -m | sed -n 2p\n",
        ),
        Some("status") | None => remote(
            "echo \"k3s: $(systemctl is-active k3s)\"; sudo k3s kubectl get nodes 2>&1 | head -3; sudo k3s kubectl get pods -A 2>&1 | head -20\n",
        ),
        Some("kubectl") if args.len() >= 2 => {
            let q: Vec<String> = args[1..].iter().map(|a| sh_quote(a)).collect();
            remote(&format!("sudo k3s kubectl {}\n", q.join(" ")))
        }
        _ => {
            eprintln!("usage: ps4ctl k8s [--on mini-node|workstation] up | down | status | kubectl <args>");
            ExitCode::from(2)
        }
    }
}
