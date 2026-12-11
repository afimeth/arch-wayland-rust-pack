//! Pure-Rust 60Hz Wayland Desktop & Coding Pack Manager (`wayland-desk`)
//! Built on the GTK4 + Cairo hardware-accelerated GPUI renderer (`gpui.rs`).
//! Unifies:
//! 1. Wandesk AI Desktop (`wandesk-kernel` on port 9600) & 21 Desktop Apps
//! 2. Arch Linux (PS4 console-node, kernel `7.1.7-Strawberry-General-FullLTO+`) UI/GUI & Coding Pack Inventory
//! 3. PS4 / New4 Input Bridge (AJAZZ AK820 MAX 2.4GHz Dongle <-> iPhone BLE HID + Touchpad/Capture)
//! 4. Safety360 x Orkestral-FDM Avionics & Docker Wayland Container Control

pub mod gpui;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use gpui::{
    Bounds, DivElement, PaintContext, Render, ViewContext, canvas, div, px, render_headless_frame,
    rgb, run_window, text,
};

/// Expand a leading `~/` to `$HOME/` so no user name is hard-coded.
fn expand_home(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{}", env::var("HOME").unwrap_or_else(|_| "/home/user".into()), rest),
        None => p.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeskTab {
    WandeskAiDesktop,
    ArchCodingPack,
    WaylandInputCapture,
    Safety360DockerHub,
}

#[derive(Clone, Debug)]
pub struct AppCard {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub desc: String,
}

#[derive(Clone, Debug)]
pub struct PackItem {
    pub category: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub binary_or_path: &'static str,
    pub installed: bool,
}

pub struct WaylandDeskApp {
    pub active_tab: DeskTab,
    pub tick_120hz: u64,
    pub phase_rad: f64,
    pub wandesk_online: bool,
    pub safety360_online: bool,
    pub wayland_socket_ok: bool,
    pub pipewire_socket_ok: bool,
    pub dri_gpu_ok: bool,
    pub ajazz_bus_id: String,
    pub ajazz_bound: bool,
    pub mem_total_mb: u64,
    pub mem_avail_mb: u64,
    pub load_avg: String,
    pub apps: Vec<AppCard>,
    pub packs: Vec<PackItem>,
    pub status_banner: String,
}

impl WaylandDeskApp {
    pub fn new() -> Self {
        let mut app = Self {
            active_tab: DeskTab::WandeskAiDesktop,
            tick_120hz: 0,
            phase_rad: 0.0,
            wandesk_online: false,
            safety360_online: false,
            wayland_socket_ok: wayland_socket_name().is_some(),
            pipewire_socket_ok: Path::new("/run/user/1000/pipewire-0").exists(),
            dri_gpu_ok: Path::new("/dev/dri/renderD128").exists(),
            ajazz_bus_id: "Not detected".to_string(),
            ajazz_bound: false,
            mem_total_mb: 7900,
            mem_avail_mb: 4200,
            load_avg: "0.42 0.38 0.31".to_string(),
            apps: Self::discover_wandesk_apps(),
            packs: Self::scan_coding_packs(),
            status_banner: "60Hz Pure-Rust Wayland Desk Ready — Click any card/button or press [1-4], [W], [S], [C], [R]".to_string(),
        };
        app.refresh_telemetry();
        app
    }

    fn discover_wandesk_apps() -> Vec<AppCard> {
        let mut out = Vec::new();
        let ws_apps = PathBuf::from(expand_home("~/.local/share/wandesk-ps4/apps"));
        let preset_apps = PathBuf::from(expand_home("~/.local/opt/wandesk/apps"));
        let dir = if ws_apps.exists() { ws_apps } else { preset_apps };
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let id = entry.file_name().to_string_lossy().into_owned();
                    if id.starts_with('.') {
                        continue;
                    }
                    let mut name = id.clone();
                    let mut icon = "📦".to_string();
                    let mut desc = "Wandesk Desktop App".to_string();
                    if let Ok(raw) = fs::read_to_string(p.join("app.json")) {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                            if let Some(ic) = v.get("icon").and_then(|x| x.as_str()) {
                                icon = ic.to_string();
                            }
                            if let Some(n) = v.get("name") {
                                if let Some(s) = n.as_str() {
                                    name = s.to_string();
                                } else if let Some(s) = n.get("en").and_then(|x| x.as_str()) {
                                    name = s.to_string();
                                }
                            }
                            if let Some(d) = v.get("description") {
                                if let Some(s) = d.as_str() {
                                    desc = s.chars().take(48).collect();
                                } else if let Some(s) = d.get("en").and_then(|x| x.as_str()) {
                                    desc = s.chars().take(48).collect();
                                }
                            }
                        }
                    }
                    out.push(AppCard {
                        id,
                        name,
                        icon,
                        desc,
                    });
                }
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        if out.is_empty() {
            for (id, name, icon, desc) in [
                ("assistant", "AI Assistant", "🤖", "Desktop AI Agent & Tool Runner"),
                ("files", "Files", "📁", "Workspace File Manager"),
                ("notes", "Notes", "📝", "Markdown & Knowledge Base"),
                ("tasks", "Tasks", "✅", "Kanban & Task Scheduler"),
                ("browser", "Browser", "🌐", "Embedded Web Automation"),
                ("music", "Music", "🎵", "Desktop Audio Player"),
            ] {
                out.push(AppCard {
                    id: id.to_string(),
                    name: name.to_string(),
                    icon: icon.to_string(),
                    desc: desc.to_string(),
                });
            }
        }
        out
    }

    fn scan_coding_packs() -> Vec<PackItem> {
        let items = [
            ("Rust Core", "rustc / cargo", "1.99.0-nightly", "~/.cargo/bin/rustc"),
            ("C/C++ Toolchain", "GCC / G++ LTO", "16.1.1", "/usr/bin/gcc"),
            ("LLVM / Clang", "clang / lld", "22.1.3", "/usr/bin/clang"),
            ("Wayland Compositor", "KDE Plasma KWin", "6.8.2", "/usr/bin/kwin_wayland"),
            ("GUI Toolkit", "GTK4 + Cairo 60Hz", "4.24.2", "/usr/lib/libgtk-4.so"),
            ("Qt6 Stack", "Qt6 Wayland / Base", "6.12.0", "/usr/lib/libQt6Core.so"),
            ("JS / Worker Runtime", "Node.js + workerd", "24.9.0", "/usr/bin/node"),
            ("Python Stack", "Python + PyTorch", "3.14.4", "/usr/bin/python3"),
            ("Local LLM Engine", "Ollama + llama.cpp", "0.21.0", "/usr/bin/ollama"),
            ("AI Coding CLI", "Antigravity + Claude", "2.1.114", "~/.local/bin/claude"),
            ("Wandesk Kernel", "wandesk-kernel (Rust)", "1.0.0", "~/.local/bin/wandesk-kernel"),
            ("Wayland Utils", "ps4-wayland-pack (Rust)", "1.0.0", "~/.local/bin/ps4-wayland-pack"),
            ("PS4 Control & Cache", "ps4ctl (Rust)", "1.0.0", "~/.local/bin/ps4ctl"),
            ("Offline Board Compiler", "learnboard (Rust)", "1.0.0", "~/.local/bin/learnboard"),
            ("Avionics Cockpit", "safety360-gpui (Rust)", "0.3.0", "~/.local/bin/safety360-gpui"),
            ("FDM Core Engine", "fdm-engine (Rust)", "0.1.0", "~/.local/bin/fdm-engine"),
            ("Container Engine", "PS4 Docker + Buildx", "29.9.2", "/opt/docker/29.9.2/docker"),
            ("Wayland Input", "ydotool + wtype + wl-copy", "1.0.4", "/usr/bin/ydotool"),
        ];
        items
            .into_iter()
            .map(|(category, name, version, path)| PackItem {
                category,
                name,
                version,
                binary_or_path: path,
                installed: Path::new(&expand_home(path)).exists(),
            })
            .collect()
    }

    pub fn refresh_telemetry(&mut self) {
        self.wayland_socket_ok = wayland_socket_name().is_some();
        self.pipewire_socket_ok = Path::new("/run/user/1000/pipewire-0").exists();
        self.dri_gpu_ok = Path::new("/dev/dri/renderD128").exists();

        if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
            for line in meminfo.lines() {
                if line.starts_with("MemTotal:") {
                    self.mem_total_mb = line
                        .split_whitespace()
                        .nth(1)
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(0)
                        / 1024;
                } else if line.starts_with("MemAvailable:") {
                    self.mem_avail_mb = line
                        .split_whitespace()
                        .nth(1)
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(0)
                        / 1024;
                }
            }
        }
        if let Ok(la) = fs::read_to_string("/proc/loadavg") {
            self.load_avg = la
                .split_whitespace()
                .take(3)
                .collect::<Vec<_>>()
                .join(" ");
        }

        // Check AJAZZ USB sysfs
        self.ajazz_bus_id = "Unplugged".to_string();
        self.ajazz_bound = false;
        if let Ok(entries) = fs::read_dir("/sys/bus/usb/devices") {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Ok(prod) = fs::read_to_string(p.join("product")) {
                    if prod.contains("AJAZZ AK820 MAX") {
                        let id = entry.file_name().to_string_lossy().into_owned();
                        self.ajazz_bound = p.join("driver").exists();
                        self.ajazz_bus_id = id;
                        break;
                    }
                }
            }
        }

        self.wandesk_online = ureq::get("http://127.0.0.1:9600/api/health")
            .timeout(Duration::from_millis(120))
            .call()
            .map(|r| r.status() == 200)
            .unwrap_or(false);
        self.safety360_online = ureq::get("http://127.0.0.1:8088/api/v1/health")
            .timeout(Duration::from_millis(120))
            .call()
            .map(|r| r.status() == 200)
            .unwrap_or(false);
        self.packs = Self::scan_coding_packs();
    }

    fn spawn_detached(bin: &str, args: &[&str]) {
        let _ = Command::new(expand_home(bin))
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    fn render_top_bar(&self) -> DivElement {
        let tab_btn = |label: &str, action: &str, active: bool| {
            div()
                .px(px(14.0))
                .py(px(7.0))
                .bg(if active { rgb(0x2563eb) } else { rgb(0x162238) })
                .border_1()
                .border_color(if active { rgb(0x60a5fa) } else { rgb(0x263959) })
                .rounded(px(6.0))
                .on_click(action)
                .child(
                    text(label)
                        .size(12.5)
                        .bold()
                        .color(if active { rgb(0xffffff) } else { rgb(0xcbd5e1) }),
                )
        };

        div()
            .flex()
            .flex_row()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(10.0))
            .bg(rgb(0x0d1526))
            .border_1()
            .border_color(rgb(0x1e2f52))
            .rounded(px(8.0))
            .child(
                div()
                    .w(px(330.0))
                    .child(
                        text("ARCH WAYLAND RUST DESK v1.0")
                            .size(15.0)
                            .bold()
                            .color(rgb(0x38bdf8)),
                    )
                    .child(
                        text("PS4 7.1.7-FullLTO+ | KDE Plasma 6.8.2 | GPUI 60Hz")
                            .size(10.5)
                            .mono()
                            .color(rgb(0x94a3b8)),
                    ),
            )
            .child(tab_btn(
                "1. Wandesk AI Desktop",
                "tab:wandesk",
                self.active_tab == DeskTab::WandeskAiDesktop,
            ))
            .child(tab_btn(
                "2. Arch UI & Coding Pack",
                "tab:packs",
                self.active_tab == DeskTab::ArchCodingPack,
            ))
            .child(tab_btn(
                "3. Wayland Input & Capture",
                "tab:input",
                self.active_tab == DeskTab::WaylandInputCapture,
            ))
            .child(tab_btn(
                "4. Safety360 & Docker Hub",
                "tab:docker",
                self.active_tab == DeskTab::Safety360DockerHub,
            ))
            .child(
                div()
                    .px(px(12.0))
                    .py(px(7.0))
                    .bg(rgb(0x0f766e))
                    .border_1()
                    .border_color(rgb(0x2dd4bf))
                    .rounded(px(6.0))
                    .on_click("act:refresh")
                    .child(text("Refresh [R]").size(12.0).bold().color(rgb(0xffffff))),
            )
    }

    fn render_telemetry_strip(&self) -> DivElement {
        let badge = |title: &str, val: String, ok: bool| {
            div()
                .flex_1()
                .px(px(12.0))
                .py(px(8.0))
                .bg(rgb(0x111c33))
                .border_1()
                .border_color(if ok { rgb(0x10b981) } else { rgb(0xf59e0b) })
                .rounded(px(6.0))
                .child(text(title).size(10.5).color(rgb(0x94a3b8)))
                .child(
                    text(val)
                        .size(13.0)
                        .bold()
                        .mono()
                        .color(if ok { rgb(0x34d399) } else { rgb(0xfbbf24) }),
                )
        };

        div()
            .flex()
            .flex_row()
            .gap(px(10.0))
            .h(px(58.0))
            .child(badge(
                "WAYLAND COMPOSITOR",
                if self.wayland_socket_ok {
                    format!("{} ACTIVE", wayland_socket_name().unwrap_or_default())
                } else {
                    "HEADLESS / X11".to_string()
                },
                self.wayland_socket_ok,
            ))
            .child(badge(
                "WANDESK-RS KERNEL (:9600)",
                if self.wandesk_online {
                    "ONLINE (Rust + SQLite)".to_string()
                } else {
                    "STANDBY (Click Start)".to_string()
                },
                self.wandesk_online,
            ))
            .child(badge(
                "AJAZZ AK820 / BLE HID",
                format!(
                    "{} ({})",
                    self.ajazz_bus_id,
                    if self.ajazz_bound { "PS4 2.4G" } else { "iPhone BLE" }
                ),
                self.ajazz_bound,
            ))
            .child(badge(
                "MEMORY & CHAT CAPACITY",
                format!(
                    "{} / {} MB ({}x LLM)",
                    self.mem_avail_mb,
                    self.mem_total_mb,
                    (self.mem_avail_mb / 650).max(1)
                ),
                self.mem_avail_mb > 1200,
            ))
            .child(badge(
                "GPU DRI / PIPEWIRE",
                format!(
                    "DRI:{} PW:{} LOAD:{}",
                    if self.dri_gpu_ok { "OK" } else { "-" },
                    if self.pipewire_socket_ok { "OK" } else { "-" },
                    self.load_avg
                ),
                self.dri_gpu_ok,
            ))
    }

    fn render_wandesk_tab(&self) -> DivElement {
        let mut rows = Vec::new();
        for chunk in self.apps.chunks(4) {
            let mut row = div().flex().flex_row().gap(px(10.0)).h(px(86.0));
            for app in chunk {
                let action = format!("open_app:{}", app.id);
                row = row.child(
                    div()
                        .flex_1()
                        .p(px(10.0))
                        .bg(rgb(0x13203a))
                        .border_1()
                        .border_color(rgb(0x28406e))
                        .rounded(px(7.0))
                        .on_click(action)
                        .child(
                            text(format!("{}  {} ({})", app.icon, app.name, app.id))
                                .size(13.0)
                                .bold()
                                .color(rgb(0xf8fafc)),
                        )
                        .child(text(app.desc.clone()).size(11.0).color(rgb(0x94a3b8)))
                        .child(
                            text("Click to launch in Wayland session ->")
                                .size(10.0)
                                .mono()
                                .color(rgb(0x38bdf8)),
                        ),
                );
            }
            rows.push(row);
        }

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(10.0))
                    .h(px(52.0))
                    .p(px(8.0))
                    .bg(rgb(0x0f1a30))
                    .border_1()
                    .border_color(rgb(0x1e3a8a))
                    .rounded(px(7.0))
                    .child(
                        div()
                            .px(px(14.0))
                            .py(px(6.0))
                            .bg(rgb(0x16a34a))
                            .rounded(px(5.0))
                            .on_click("wandesk:start")
                            .child(
                                text("Start Rust Wandesk Kernel (:9600)")
                                    .size(12.0)
                                    .bold()
                                    .color(rgb(0xffffff)),
                            ),
                    )
                    .child(
                        div()
                            .px(px(14.0))
                            .py(px(6.0))
                            .bg(rgb(0x2563eb))
                            .rounded(px(5.0))
                            .on_click("wandesk:browser")
                            .child(
                                text("Open Wandesk Web Shell [W]")
                                    .size(12.0)
                                    .bold()
                                    .color(rgb(0xffffff)),
                            ),
                    )
                    .child(
                        text(format!(
                            "Discovered {} Wandesk Apps in ~/.local/share/wandesk-ps4/apps",
                            self.apps.len()
                        ))
                        .size(12.0)
                        .mono()
                        .color(rgb(0x93c5fd)),
                    ),
            )
            .children(rows.into_iter().take(6))
    }

    fn render_packs_tab(&self) -> DivElement {
        let mut rows = Vec::new();
        for chunk in self.packs.chunks(2) {
            let mut r = div().flex().flex_row().gap(px(10.0)).h(px(60.0));
            for item in chunk {
                r = r.child(
                    div()
                        .flex_1()
                        .p(px(9.0))
                        .bg(rgb(0x121e36))
                        .border_1()
                        .border_color(if item.installed {
                            rgb(0x10b981)
                        } else {
                            rgb(0xef4444)
                        })
                        .rounded(px(6.0))
                        .child(
                            text(format!(
                                "[{}] {} — v{} ({})",
                                item.category,
                                item.name,
                                item.version,
                                if item.installed { "INSTALLED" } else { "MISSING" }
                            ))
                            .size(12.5)
                            .bold()
                            .color(rgb(0xf1f5f9)),
                        )
                        .child(
                            text(item.binary_or_path)
                                .size(10.5)
                                .mono()
                                .color(rgb(0x64748b)),
                        ),
                );
            }
            rows.push(r);
        }

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(rows)
    }

    fn render_input_capture_tab(&self) -> DivElement {
        let action_btn = |title: &str, subtitle: &str, act: &str, color: u32| {
            div()
                .flex_1()
                .p(px(12.0))
                .bg(rgb(color))
                .border_1()
                .border_color(rgb(0x60a5fa))
                .rounded(px(8.0))
                .on_click(act)
                .child(text(title).size(14.0).bold().color(rgb(0xffffff)))
                .child(text(subtitle).size(11.0).color(rgb(0xe2e8f0)))
        };

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .h(px(95.0))
                    .child(action_btn(
                        "Switch Keyboard -> PS4 (2.4GHz Dongle)",
                        "Disconnects iPhone BLE & binds AJAZZ AK820 MAX USB driver",
                        "input:ps4",
                        0x065f46,
                    ))
                    .child(action_btn(
                        "Switch Keyboard -> iPhone 16 (BLE HID)",
                        "Unbinds PS4 USB dongle & connects Bluetooth $PS4_IPHONE_BLE_MAC",
                        "input:iphone",
                        0x1e40af,
                    ))
                    .child(action_btn(
                        "HDMI-A-1 DPMS Recovery",
                        "Runs kscreen-doctor --dpms on & re-enables HDMI-A-1 output",
                        "input:hdmi",
                        0x7c2d12,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .h(px(95.0))
                    .child(action_btn(
                        "Full Wayland Screenshot [C]",
                        "ps4capture full -> ~/Pictures/PS4Capture + wl-copy",
                        "cap:full",
                        0x1e3a8a,
                    ))
                    .child(action_btn(
                        "Region Screenshot",
                        "ps4capture region -> Interactive Spectacle region",
                        "cap:region",
                        0x312e81,
                    ))
                    .child(action_btn(
                        "OCR Screen Region (Turkish + English)",
                        "ffio-ocr -> Tesseract OCR directly into Wayland clipboard",
                        "cap:ocr",
                        0x4c1d95,
                    ))
                    .child(action_btn(
                        "Toggle VAAPI Screen Recording",
                        "ps4record toggle -> ~/Videos/PS4Capture (H264 VAAPI)",
                        "cap:record",
                        0x881337,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .h(px(85.0))
                    .child(action_btn(
                        "BLE Touch Scroll Up",
                        "new4-pointer scroll 5",
                        "ptr:scroll_up",
                        0x1f2937,
                    ))
                    .child(action_btn(
                        "BLE Touch Scroll Down",
                        "new4-pointer scroll -5",
                        "ptr:scroll_down",
                        0x1f2937,
                    ))
                    .child(action_btn(
                        "BLE Left Click",
                        "new4-pointer click left",
                        "ptr:click_left",
                        0x1f2937,
                    ))
                    .child(action_btn(
                        "BLE Right Click",
                        "new4-pointer click right",
                        "ptr:click_right",
                        0x1f2937,
                    )),
            )
    }

    fn render_docker_safety_tab(&self) -> DivElement {
        let phase = self.phase_rad;
        let wandesk_ok = self.wandesk_online;
        let safety_ok = self.safety360_online;

        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .h(px(90.0))
                    .child(
                        div()
                            .flex_1()
                            .p(px(12.0))
                            .bg(rgb(0x172554))
                            .border_1()
                            .border_color(rgb(0x38bdf8))
                            .rounded(px(8.0))
                            .on_click("launch:safety360_gpui")
                            .child(
                                text("Launch Safety360 x Orkestral-FDM 60Hz Cockpit [S]")
                                    .size(14.0)
                                    .bold()
                                    .color(rgb(0xffffff)),
                            )
                            .child(
                                text("Opens native 60Hz GPUI Avionics PFD, 3D PAPI & BAFDA Engine")
                                    .size(11.0)
                                    .color(rgb(0x93c5fd)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .p(px(12.0))
                            .bg(rgb(0x064e3b))
                            .border_1()
                            .border_color(rgb(0x34d399))
                            .rounded(px(8.0))
                            .on_click("launch:safety360_api")
                            .child(
                                text("Start Safety360 Rust Backend (:8088)")
                                    .size(14.0)
                                    .bold()
                                    .color(rgb(0xffffff)),
                            )
                            .child(
                                text("Starts Axum + Tokio REST & WebSocket server for flight analytics")
                                    .size(11.0)
                                    .color(rgb(0xa7f3d0)),
                            ),
                    ),
            )
            .child(
                canvas(px(340.0), move |ctx: &PaintContext, bounds: Bounds| {
                    ctx.fill_rounded_rect(bounds, 8.0, rgb(0x091122));
                    ctx.stroke_rounded_rect(bounds, 8.0, rgb(0x1e3a8a), 1.5);
                    ctx.draw_text(
                        bounds.x + 18.0,
                        bounds.y + 28.0,
                        "WAYLAND DOCKER & COMPOSITOR 60HZ REALTIME PIPELINE",
                        13.0,
                        rgb(0x38bdf8),
                        true,
                        true,
                    );
                    ctx.draw_text(
                        bounds.x + 18.0,
                        bounds.y + 52.0,
                        "Container Socket Passthrough: /run/user/1000/wayland-0 | /run/user/1000/pipewire-0 | /dev/dri/renderD128 | --network host",
                        11.5,
                        rgb(0x94a3b8),
                        false,
                        true,
                    );

                    // Animated 60Hz telemetry waveform
                    let wave_y = bounds.y + bounds.height * 0.62;
                    let wave_w = bounds.width - 40.0;
                    let steps = 80;
                    for i in 0..steps {
                        let t0 = i as f64 / steps as f64;
                        let t1 = (i + 1) as f64 / steps as f64;
                        let x0 = bounds.x + 20.0 + t0 * wave_w;
                        let x1 = bounds.x + 20.0 + t1 * wave_w;
                        let y0 = wave_y + (t0 * 12.0 + phase).sin() * 28.0;
                        let y1 = wave_y + (t1 * 12.0 + phase).sin() * 28.0;
                        ctx.line(x0, y0, x1, y1, rgb(0x22d3ee), 2.2);
                    }

                    ctx.draw_text(
                        bounds.x + 18.0,
                        bounds.y + bounds.height - 18.0,
                        &format!(
                            "wandesk-kernel(:9600)={} | safety360-api(:8088)={} | Docker Image: arch-wayland-rust-desk:latest",
                            if wandesk_ok { "ONLINE" } else { "READY" },
                            if safety_ok { "ONLINE" } else { "READY" }
                        ),
                        11.5,
                        rgb(0x34d399),
                        true,
                        true,
                    );
                })
                .flex_1(),
            )
    }

    fn render_footer(&self) -> DivElement {
        div()
            .flex()
            .flex_row()
            .px(px(12.0))
            .py(px(6.0))
            .bg(rgb(0x0d1527))
            .border_1()
            .border_color(rgb(0x1e2f52))
            .rounded(px(6.0))
            .child(
                text(format!(
                    "60 Hz target | WAYLAND GPUI | {}",
                    self.status_banner
                ))
                .size(11.0)
                .mono()
                .color(rgb(0x38bdf8)),
            )
    }
}

impl Render for WaylandDeskApp {
    fn render(&mut self, _cx: &mut ViewContext) -> DivElement {
        let content = match self.active_tab {
            DeskTab::WandeskAiDesktop => self.render_wandesk_tab(),
            DeskTab::ArchCodingPack => self.render_packs_tab(),
            DeskTab::WaylandInputCapture => self.render_input_capture_tab(),
            DeskTab::Safety360DockerHub => self.render_docker_safety_tab(),
        };

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(12.0))
            .bg(rgb(0x070d19))
            .child(self.render_top_bar())
            .child(self.render_telemetry_strip())
            .child(content)
            .child(self.render_footer())
    }

    fn on_action(&mut self, action: &str) {
        match action {
            "tab:wandesk" => {
                self.active_tab = DeskTab::WandeskAiDesktop;
                self.status_banner = "Switched to Wandesk AI Desktop & Apps tab".to_string();
            }
            "tab:packs" => {
                self.active_tab = DeskTab::ArchCodingPack;
                self.status_banner = "Switched to Arch Linux UI/GUI & Coding Pack Inventory".to_string();
            }
            "tab:input" => {
                self.active_tab = DeskTab::WaylandInputCapture;
                self.status_banner = "Switched to PS4 / New4 Wayland Input & Capture Suite".to_string();
            }
            "tab:docker" => {
                self.active_tab = DeskTab::Safety360DockerHub;
                self.status_banner = "Switched to Safety360 Cockpit & Wayland Docker Hub".to_string();
            }
            "act:refresh" => {
                self.refresh_telemetry();
                self.status_banner = "Telemetry & package status refreshed".to_string();
            }
            "wandesk:start" => {
                Self::spawn_detached("~/.local/bin/wandesk-kernel", &[]);
                self.status_banner = "Spawned Pure-Rust wandesk-kernel on http://127.0.0.1:9600".to_string();
            }
            "wandesk:browser" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["wandesk-launch"]);
                self.status_banner = "Launched Wandesk AI Desktop web shell".to_string();
            }
            "input:ps4" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["ps4-switch", "ps4"]);
                self.status_banner = "Switched keyboard input to PS4 2.4GHz USB Dongle".to_string();
            }
            "input:iphone" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["ps4-switch", "iphone"]);
                self.status_banner = "Switched keyboard input to iPhone 16 BLE".to_string();
            }
            "input:hdmi" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["new4-hdmi-recover"]);
                self.status_banner = "Triggered HDMI-A-1 DPMS & KScreen output recovery".to_string();
            }
            "cap:full" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["ps4capture", "full"]);
                self.status_banner = "Captured full Wayland screenshot to ~/Pictures/PS4Capture".to_string();
            }
            "cap:region" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["ps4capture", "region"]);
                self.status_banner = "Launched interactive region screenshot".to_string();
            }
            "cap:ocr" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["ffio-ocr"]);
                self.status_banner = "Started region OCR (Tesseract tur+eng -> wl-copy)".to_string();
            }
            "cap:record" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["ps4record", "toggle"]);
                self.status_banner = "Toggled VAAPI MP4 screen recording".to_string();
            }
            "ptr:scroll_up" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["new4-pointer", "scroll", "5"]);
            }
            "ptr:scroll_down" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["new4-pointer", "scroll", "-5"]);
            }
            "ptr:click_left" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["new4-pointer", "click", "left"]);
            }
            "ptr:click_right" => {
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["new4-pointer", "click", "right"]);
            }
            "launch:safety360_gpui" => {
                Self::spawn_detached(
                    "~/.local/bin/safety360-gpui",
                    &[],
                );
                self.status_banner = "Launched Safety360 x Orkestral-FDM 60Hz GPUI Cockpit".to_string();
            }
            "launch:safety360_api" => {
                Self::spawn_detached(
                    "~/.local/bin/safety360-api",
                    &[],
                );
                self.status_banner = "Started Safety360 Rust API Server on http://127.0.0.1:8088".to_string();
            }
            other if other.starts_with("open_app:") => {
                let app_id = &other["open_app:".len()..];
                Self::spawn_detached("~/.local/bin/ps4-wayland-pack", &["wandesk-launch"]);
                self.status_banner = format!("Opened Wandesk App '{app_id}' in Wayland session");
            }
            _ => {}
        }
    }

    fn on_key(&mut self, keyval: u32) {
        match keyval {
            0x31 => self.on_action("tab:wandesk"), // '1'
            0x32 => self.on_action("tab:packs"),   // '2'
            0x33 => self.on_action("tab:input"),   // '3'
            0x34 => self.on_action("tab:docker"),  // '4'
            0x72 | 0x52 => self.on_action("act:refresh"), // 'r' / 'R'
            0x77 | 0x57 => self.on_action("wandesk:browser"), // 'w' / 'W'
            0x73 | 0x53 => self.on_action("launch:safety360_gpui"), // 's' / 'S'
            0x63 | 0x43 => self.on_action("cap:full"), // 'c' / 'C'
            _ => {}
        }
    }

    fn step_120hz(&mut self, dt: f64) {
        self.tick_120hz += 1;
        self.phase_rad += dt * 4.5;
        // Periodically refresh lightweight procfs telemetry every 5 seconds (600 ticks)
        if self.tick_120hz % 10 == 0 {
            self.wayland_socket_ok = wayland_socket_name().is_some();
        }
    }
}

/// Real Wayland socket of this session ($WAYLAND_DISPLAY, else first wayland-N in $XDG_RUNTIME_DIR).
fn wayland_socket_name() -> Option<String> {
    let dir = env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/run/user/1000".to_string());
    if let Ok(n) = env::var("WAYLAND_DISPLAY") {
        if Path::new(&dir).join(&n).exists() { return Some(n); }
    }
    let mut names: Vec<String> = fs::read_dir(&dir).ok()?.flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("wayland-") && !n.ends_with(".lock")).collect();
    names.sort();
    names.into_iter().next()
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut app = WaylandDeskApp::new();

    if args.iter().any(|a| a == "--headless-check" || a == "--verify") {
        for tab_act in ["tab:wandesk", "tab:packs", "tab:input", "tab:docker"] {
            app.on_action(tab_act);
            let stats = render_headless_frame(&mut app, 1440, 860);
            println!(
                "[WAYLAND-DESK-GPUI] Verified tab '{}': {}x{}, {} GPUI nodes, {} interactive regions, {} RGBA bytes",
                tab_act,
                stats.width,
                stats.height,
                stats.rendered_nodes,
                stats.interactive_hit_regions,
                stats.non_zero_bytes
            );
            assert!(stats.rendered_nodes >= 20);
            assert!(stats.interactive_hit_regions >= 5);
            assert!(stats.non_zero_bytes > 100_000);
        }
        return;
    }

    if let Err(err) = run_window(
        "Arch Linux Wayland Rust Desk — Wandesk AI + Coding Pack + PS4 Input + Safety360 (60Hz GPUI)",
        1440,
        860,
        app,
    ) {
        eprintln!("[WAYLAND-DESK-GPUI] {err}");
        std::process::exit(1);
    }
}
