//! ps4ctl: one pure-Rust control tool for the PS4 Arch host (no kernel changes).
//!
//! status            memory, zram, swap, tmpfs, CPU clusters, GPU memory, storage
//! gpu               per-process VRAM / GTT (from DRM fdinfo)
//! cache             report (and with --clean remove) rebuildable cargo artifacts in /tmp
//! build <cmd...>    run a command on Jaguar cluster B (cpus 4-7), nice 10, idle IO
//! pod ps|up|down    rootless podman pods (podman kube play)
//! init|list|ps|up|down|pipeline   on-demand unit orchestrator (see orch.rs)
//!
//! Read-only except: `cache --clean` (only /tmp/*-target debug + incremental dirs),
//! `build` (spawns your command) and `pod up|down` (calls podman).

mod ci;
mod net;
mod k8s;
mod links;
mod orch;
mod tune;

use std::collections::HashSet;
use std::env;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};

const CLUSTER_A: std::ops::RangeInclusive<usize> = 0..=3; // UI cluster (own 2 MiB L2)
const CLUSTER_B: std::ops::RangeInclusive<usize> = 4..=7; // build / background cluster

fn read(p: &str) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

fn read_u64(p: &str) -> Option<u64> {
    read(p)?.split_whitespace().next()?.parse().ok()
}

fn mib(bytes: u64) -> u64 {
    bytes / 1024 / 1024
}

fn meminfo() -> std::collections::HashMap<String, u64> {
    let mut m = std::collections::HashMap::new();
    if let Some(s) = read("/proc/meminfo") {
        for l in s.lines() {
            let mut it = l.split_whitespace();
            if let (Some(k), Some(v)) = (it.next(), it.next()) {
                if let Ok(v) = v.parse::<u64>() {
                    m.insert(k.trim_end_matches(':').to_string(), v * 1024);
                }
            }
        }
    }
    m
}

fn statvfs(path: &str) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(path).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let bs = s.f_frsize as u64;
    Some((s.f_blocks as u64 * bs, s.f_bavail as u64 * bs))
}

fn dir_size(p: &Path) -> u64 {
    let mut total = 0;
    if let Ok(rd) = fs::read_dir(p) {
        for e in rd.flatten() {
            if let Ok(md) = e.metadata() {
                if md.is_dir() {
                    total += dir_size(&e.path());
                } else {
                    total += md.len();
                }
            }
        }
    }
    total
}

fn cluster_report() {
    for (name, r) in [("A (UI)", CLUSTER_A), ("B (build)", CLUSTER_B)] {
        let mut mhz = Vec::new();
        for c in r.clone() {
            if let Some(khz) = read_u64(&format!("/sys/devices/system/cpu/cpu{c}/cpufreq/scaling_cur_freq")) {
                mhz.push(khz / 1000);
            }
        }
        let gov = read(&format!("/sys/devices/system/cpu/cpu{}/cpufreq/scaling_governor", r.start())).unwrap_or_default();
        let l1d = read(&format!("/sys/devices/system/cpu/cpu{}/cache/index0/size", r.start())).unwrap_or_else(|| "32K".into());
        let l1i = read(&format!("/sys/devices/system/cpu/cpu{}/cache/index1/size", r.start())).unwrap_or_else(|| "32K".into());
        let l2 = read(&format!("/sys/devices/system/cpu/cpu{}/cache/index2/size", r.start())).unwrap_or_else(|| "2048K".into());
        println!("  cluster {name:<10} cpus {}-{}  MHz {:?}  governor {gov}  cache L1d={l1d} L1i={l1i} L2={l2}", r.start(), r.end(), mhz);
    }
    if let Some(l) = read("/proc/loadavg") {
        println!("  loadavg {}", l.split_whitespace().take(3).collect::<Vec<_>>().join(" "));
    }
}

fn status() {
    let m = meminfo();
    let g = |k: &str| m.get(k).copied().unwrap_or(0);
    println!("MEMORY (UMA, shared with GPU)");
    println!("  total {} MiB  available {} MiB  cached {} MiB  shmem {} MiB", mib(g("MemTotal")), mib(g("MemAvailable")), mib(g("Cached")), mib(g("Shmem")));
    println!("  swap  {} / {} MiB used", mib(g("SwapTotal") - g("SwapFree")), mib(g("SwapTotal")));
    // zram mm_stat: orig_data_size compr_data_size mem_used_total ...
    if let Some(s) = read("/sys/block/zram0/mm_stat") {
        let v: Vec<u64> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if v.len() >= 3 && v[1] > 0 {
            println!("  zram  data {} MiB -> {} MiB resident (ratio {:.1}:1)", mib(v[0]), mib(v[2]), v[0] as f64 / v[2].max(1) as f64);
        }
    }
    if let Some((t, a)) = statvfs("/tmp") {
        println!("  /tmp  (tmpfs = RAM) {} MiB used of {} MiB", mib(t - a), mib(t));
    }
    println!("CPU");
    cluster_report();
    println!("GPU (amdgpu, dpm disabled: clocks fixed)");
    let d = "/sys/class/drm/card0/device";
    let pair = |u: &str, t: &str| -> String {
        match (read_u64(&format!("{d}/{u}")), read_u64(&format!("{d}/{t}"))) {
            (Some(u), Some(t)) => format!("{} / {} MiB ({}%)", mib(u), mib(t), u * 100 / t.max(1)),
            _ => "n/a".into(),
        }
    };
    println!("  VRAM {}", pair("mem_info_vram_used", "mem_info_vram_total"));
    println!("  GTT  {}", pair("mem_info_gtt_used", "mem_info_gtt_total"));
    println!("STORAGE");
    for p in ["/", "/home", "/tmp"] {
        if let Some((t, a)) = statvfs(p) {
            println!("  {p:<6} {} GiB free of {} GiB", a / 1024 / 1024 / 1024, t / 1024 / 1024 / 1024);
        }
    }
    let home = env::var("HOME").unwrap_or_default();
    let cs = dir_size(Path::new(&format!("{home}/.local/share/containers")));
    let cg = dir_size(Path::new(&format!("{home}/.cargo/registry")));
    println!("  podman storage {} MiB  cargo registry cache {} MiB", mib(cs), mib(cg));
}

fn gpu() {
    println!("{:>7}  {:<18} {:>10} {:>10}", "PID", "COMMAND", "VRAM MiB", "GTT MiB");
    let mut rows = Vec::new();
    let mut unreadable = 0;
    if let Ok(rd) = fs::read_dir("/proc") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(pid) = name.parse::<u32>() else { continue };
            let fddir = format!("/proc/{pid}/fdinfo");
            let Ok(fds) = fs::read_dir(&fddir) else {
                continue;
            };
            let mut seen: HashSet<String> = HashSet::new();
            let (mut vram, mut gtt) = (0u64, 0u64);
            let mut is_drm = false;
            for f in fds.flatten() {
                let Ok(t) = fs::read_to_string(f.path()) else { continue };
                if !t.contains("drm-driver:") {
                    continue;
                }
                is_drm = true;
                let id = t.lines().find(|l| l.starts_with("drm-client-id:")).unwrap_or("").to_string();
                if !seen.insert(id) {
                    continue; // same DRM client seen through another fd
                }
                for l in t.lines() {
                    let kib = |l: &str| l.split_whitespace().nth(1).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
                    if l.starts_with("drm-memory-vram:") {
                        vram += kib(l);
                    } else if l.starts_with("drm-memory-gtt:") {
                        gtt += kib(l);
                    }
                }
            }
            if is_drm {
                let comm = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                rows.push((vram, gtt, pid, comm.trim().to_string()));
            } else if fs::read_dir(&fddir).map(|mut d| d.next().is_none()).unwrap_or(false) {
                unreadable += 1;
            }
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    for (v, g, pid, comm) in rows {
        println!("{pid:>7}  {comm:<18} {:>10} {:>10}", v / 1024, g / 1024);
    }
    if unreadable > 0 {
        println!("(note: {unreadable} processes not readable; privileged ones such as kwin_wayland may hide VRAM)");
    }
}

fn build_running() -> bool {
    let me = unsafe { libc::getuid() };
    if let Ok(rd) = fs::read_dir("/proc") {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.parse::<u32>().is_err() {
                continue;
            }
            let comm = fs::read_to_string(format!("/proc/{n}/comm")).unwrap_or_default();
            let c = comm.trim();
            if (c == "cargo" || c == "rustc") && e.metadata().map(|m| std::os::unix::fs::MetadataExt::uid(&m) == me).unwrap_or(false) {
                return true;
            }
        }
    }
    false
}

fn cache(clean: bool) -> ExitCode {
    let mut targets = Vec::new();
    if let Ok(rd) = fs::read_dir("/tmp") {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with("-target") && e.path().is_dir() {
                targets.push(e.path());
            }
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| "/home/user".into());
    for proj in ["arch-wayland-rust-pack", "safety360-platform", "orkestral-fdm"] {
        let p = Path::new(&home).join("Projects").join(proj).join("target");
        if p.is_dir() {
            targets.push(p);
        }
    }
    let mut freeable = 0;
    let mut dirs = Vec::new();
    for t in &targets {
        for sub in ["debug", "release/incremental"] {
            let p = t.join(sub);
            if p.is_dir() {
                let s = dir_size(&p);
                println!("  {:>6} MiB  {}", mib(s), p.display());
                freeable += s;
                dirs.push(p);
            }
        }
    }
    println!("rebuildable: {} MiB (release binaries and deps are kept)", mib(freeable));
    if !clean {
        println!("run `ps4ctl cache --clean` to delete (refuses while cargo/rustc runs)");
        return ExitCode::SUCCESS;
    }
    if build_running() {
        eprintln!("refusing: cargo/rustc is running");
        return ExitCode::from(2);
    }
    for p in dirs {
        let _ = fs::remove_dir_all(&p);
    }
    println!("cleaned");
    ExitCode::SUCCESS
}

fn build(cmd: &[String]) -> ExitCode {
    if cmd.is_empty() {
        eprintln!("usage: ps4ctl build <command> [args...]   e.g. ps4ctl build cargo build --release");
        return ExitCode::from(2);
    }
    let mut c = Command::new(&cmd[0]);
    c.args(&cmd[1..]);
    // Runs in the child after fork, before exec: pin to cluster B, nice 10, idle IO class.
    unsafe {
        c.pre_exec(|| {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_ZERO(&mut set);
            for cpu in CLUSTER_B {
                libc::CPU_SET(cpu, &mut set);
            }
            if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            // ioprio_set(IOPRIO_WHO_PROCESS, 0, IOPRIO_CLASS_IDLE << 13)
            libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
            Ok(())
        });
    }
    match c.status() {
        Ok(s) => ExitCode::from(s.code().unwrap_or(1) as u8),
        Err(e) => {
            eprintln!("cannot run {}: {e}", cmd[0]);
            ExitCode::from(127)
        }
    }
}

fn pod(args: &[String]) -> ExitCode {
    let run = |a: &[&str]| -> ExitCode {
        match Command::new("podman").args(a).status() {
            Ok(s) => ExitCode::from(s.code().unwrap_or(1) as u8),
            Err(e) => {
                eprintln!("podman not runnable: {e}");
                ExitCode::from(127)
            }
        }
    };
    match args.first().map(String::as_str) {
        Some("ps") | None => run(&["pod", "ps"]),
        Some("up") if args.len() == 2 => run(&["kube", "play", "--replace", &args[1]]),
        Some("down") if args.len() == 2 => run(&["kube", "down", &args[1]]),
        _ => {
            eprintln!("usage: ps4ctl pod [ps] | up <pod.yaml> | down <pod.yaml>");
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    let a: Vec<String> = env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("status") | None => {
            status();
            ExitCode::SUCCESS
        }
        Some("gpu") => {
            gpu();
            ExitCode::SUCCESS
        }
        Some("cache") => cache(a.iter().any(|x| x == "--clean")),
        Some("build") => build(&a[1..]),
        Some("pod") => pod(&a[1..]),
        Some("ci") => ci::ci(&a[1..]),
        Some("link") => links::run(&a[1..]),
        Some("k8s") => k8s::run(&a[1..]),
        Some("tune") => tune::run(a.get(1).map(String::as_str).unwrap_or("status")),
        Some("net") => match a.get(1).map(String::as_str) {
            Some("init") => net::init(),
            Some("--check") => net::audit(true),
            _ => net::audit(false),
        },
        Some("init") => orch::init(),
        Some("list") => orch::list(),
        Some("ps") => orch::ps(),
        Some("up") if a.len() >= 2 => orch::up(&a[1], a.get(2).and_then(|t| t.parse().ok())),
        Some("down") if a.len() == 2 => orch::down(&a[1]),
        Some("pipeline") if a.len() == 3 && (a[2] == "up" || a[2] == "down") => orch::pipeline(&a[1], &a[2]),
        _ => {
            eprintln!("usage: ps4ctl status | gpu | cache [--clean] | build <cmd...> | pod [ps|up|down]\n       ps4ctl init | list | ps | up <unit> [ttl_s] | down <unit> | pipeline <name> up|down\n       ps4ctl net [--check|init] | ci [dir] [--release] | tune [status|apply|reset] | k8s up|down|status|kubectl | link init|ls|resolve|du");
            ExitCode::from(2)
        }
    }
}
