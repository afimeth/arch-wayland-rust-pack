//! `ps4ctl ci [dir] [--release]`: one local CI pipeline for the cargo workspace, run on
//! Jaguar cluster B at low priority. Required steps fail the run; advisory steps only warn.

use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};
use std::time::Instant;

fn run_pinned(dir: &str, args: &[&str]) -> bool {
    let mut c = Command::new(args[0]);
    c.args(&args[1..]).current_dir(dir).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    unsafe {
        c.pre_exec(|| {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_ZERO(&mut set);
            for cpu in 4..=7 {
                libc::CPU_SET(cpu, &mut set);
            }
            libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set);
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
            Ok(())
        });
    }
    c.status().map(|s| s.success()).unwrap_or(false)
}

pub fn ci(args: &[String]) -> ExitCode {
    let release = args.iter().any(|a| a == "--release");
    let dir = args.iter().find(|a| !a.starts_with("--")).cloned().unwrap_or_else(|| ".".into());
    // (name, required, command)
    let mut steps: Vec<(&str, bool, Vec<&str>)> = vec![
        ("fmt", false, vec!["cargo", "fmt", "--all", "--", "--check"]),
        ("check", true, vec!["cargo", "check", "--workspace"]),
        ("clippy", false, vec!["cargo", "clippy", "--workspace"]),
        ("test", true, vec!["cargo", "test", "--workspace"]),
    ];
    if release {
        steps.push(("release", true, vec!["cargo", "build", "--release", "--workspace"]));
    }
    println!("{:<10} {:<5} {:>7}", "STEP", "RESULT", "SECONDS");
    let mut failed = false;
    for (name, required, cmd) in steps {
        let t0 = Instant::now();
        let ok = run_pinned(&dir, &cmd);
        let res = if ok { "PASS" } else if required { "FAIL" } else { "WARN" };
        println!("{name:<10} {res:<5} {:>7.1}", t0.elapsed().as_secs_f32());
        if !ok && required {
            failed = true;
            break;
        }
    }
    let t0 = Instant::now();
    let net = crate::net::audit_quiet();
    println!("{:<10} {:<5} {:>7.1}", "net-audit", if net { "PASS" } else { "FAIL" }, t0.elapsed().as_secs_f32());
    if !net {
        failed = true;
    }
    if failed { ExitCode::from(1) } else { ExitCode::SUCCESS }
}
