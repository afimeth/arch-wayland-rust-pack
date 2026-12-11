//! `ps4ctl link init|ls [name[/sub]]|resolve <name[/sub]>|du <name[/sub]>`
//! One namespace for every node, directory and library, in New4's URI form:
//!   new4://<realm>/<node>/files/<name>[/sub]
//! Registry: ~/.config/ps4ctl/links.json (`ps4ctl link init` writes a placeholder example; edit it). Remote nodes are reached over the existing
//! tailnet SSH paths (script on stdin), nothing is exposed or mounted by this tool.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

const DEFAULT: &str = r#"{
  "realm": "owner",
  "nodes": {
    "console-node": { "kind": "local" },
    "mini-node":    { "ssh": "mini-node",   "wsl": "Ubuntu" },
    "workstation":  { "ssh": "workstation", "wsl": "Ubuntu" }
  },
  "links": {
    "library":      { "node": "console-node", "path": "/home/user/library", "note": "compiled learning boards shown in the browser" },
    "work":         { "node": "console-node", "path": "/home/user/Projects/arch-wayland-rust-pack" },
    "offload":      { "node": "mini-node",    "path": "/home/user/offload", "note": "cold storage moved off the workstation SSD" },
    "notes":        { "node": "mini-node",    "path": "/home/user/notes",   "note": "shared notes (mirror)" },
    "ws-c":         { "node": "workstation",  "path": "/mnt/c",             "note": "Windows C: drive as seen from WSL" },
    "ws-videos":    { "node": "workstation",  "path": "/mnt/c/Users/user/Videos" },
    "ws-docs":      { "node": "workstation",  "path": "/mnt/c/Users/user/Documents" },
    "ws-home":      { "node": "workstation",  "path": "/home/user",         "note": "WSL home" }
  }
}
"#;

fn reg_path() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/ps4ctl/links.json")
}

fn load() -> Result<serde_json::Value, String> {
    let p = reg_path();
    let s = fs::read_to_string(&p).map_err(|e| format!("{}: {e} (run `ps4ctl link init`)", p.display()))?;
    serde_json::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))
}

fn s<'a>(v: &'a serde_json::Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}

struct Resolved {
    uri: String,
    node: String,
    path: String,
    note: String,
}

fn resolve(reg: &serde_json::Value, reference: &str) -> Result<Resolved, String> {
    let prefix = format!("new4://{}/", s(reg, "realm"));
    let reference = reference.trim_start_matches(prefix.as_str()).trim_matches('/');
    // accept "name/sub" or "<node>/files/name/sub"
    let parts: Vec<&str> = reference.split('/').collect();
    let (name, sub) = if parts.len() >= 3 && parts[1] == "files" { (parts[2], parts[3..].join("/")) } else { (parts[0], parts[1..].join("/")) };
    let l = reg.get("links").and_then(|x| x.get(name)).ok_or_else(|| format!("unknown link '{name}' (see `ps4ctl link ls`)"))?;
    if sub.contains("..") || sub.contains('\n') || sub.contains('\0') {
        return Err("sub path may not contain '..' or control characters".into());
    }
    let node = s(l, "node").to_string();
    let mut path = s(l, "path").to_string();
    if !sub.is_empty() {
        path = format!("{}/{}", path.trim_end_matches('/'), sub);
    }
    let uri = format!("new4://{}/{}/files/{}{}", s(reg, "realm"), node, name, if sub.is_empty() { String::new() } else { format!("/{sub}") });
    Ok(Resolved { uri, node, path, note: s(l, "note").to_string() })
}

fn quote(p: &str) -> String {
    format!("'{}'", p.replace('\'', "'\\''"))
}

/// Run a shell snippet on a node: local directly, remote through ssh + WSL with the script on stdin.
fn on_node(reg: &serde_json::Value, node: &str, script: &str) -> ExitCode {
    let n = match reg.get("nodes").and_then(|x| x.get(node)) {
        Some(n) => n,
        None => {
            eprintln!("unknown node '{node}'");
            return ExitCode::from(2);
        }
    };
    if s(n, "kind") == "local" {
        return match Command::new("sh").args(["-c", script]).status() {
            Ok(st) => ExitCode::from(st.code().unwrap_or(1) as u8),
            Err(_) => ExitCode::from(1),
        };
    }
    let cmd = format!("wsl -d {} -e bash -s", s(n, "wsl"));
    crate::k8s::remote(s(n, "ssh"), &cmd, &format!("{script}\n"))
}

pub fn run(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("init") => {
            let p = reg_path();
            if p.exists() {
                println!("exists: {} (not overwritten)", p.display());
                return ExitCode::SUCCESS;
            }
            if let Some(d) = p.parent() {
                let _ = fs::create_dir_all(d);
            }
            match fs::write(&p, DEFAULT) {
                Ok(_) => println!("wrote {}", p.display()),
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::from(1);
                }
            }
            ExitCode::SUCCESS
        }
        Some("ls") | None => {
            let reg = match load() {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::from(1);
                }
            };
            if let Some(r) = args.get(1) {
                return match resolve(&reg, r) {
                    Ok(x) => {
                        println!("{}", x.uri);
                        on_node(&reg, &x.node, &format!("ls -la --time-style=+%F {}", quote(&x.path)))
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        ExitCode::from(2)
                    }
                };
            }
            println!("{:<11} {:<10} {:<44} PATH", "NAME", "NODE", "URI");
            if let Some(m) = reg.get("links").and_then(|x| x.as_object()) {
                for name in m.keys() {
                    if let Ok(x) = resolve(&reg, name) {
                        println!("{name:<11} {:<10} {:<44} {}{}", x.node, x.uri, x.path, if x.note.is_empty() { String::new() } else { format!("  # {}", x.note) });
                    }
                }
            }
            ExitCode::SUCCESS
        }
        Some("resolve") if args.len() == 2 => match load().and_then(|r| resolve(&r, &args[1])) {
            Ok(x) => {
                println!("uri:  {}\nnode: {}\npath: {}", x.uri, x.node, x.path);
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(2)
            }
        },
        Some("du") if args.len() == 2 => match load() {
            Ok(reg) => match resolve(&reg, &args[1]) {
                Ok(x) => on_node(&reg, &x.node, &format!("du -sh {}", quote(&x.path))),
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(2)
                }
            },
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        _ => {
            eprintln!("usage: ps4ctl link init | ls [name[/sub]] | resolve <name[/sub]> | du <name[/sub]>");
            ExitCode::from(2)
        }
    }
}
