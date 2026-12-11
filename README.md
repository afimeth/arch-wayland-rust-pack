# arch-wayland-rust-pack

**Status: proof of concept.** Not production software; interfaces and defaults change freely.

A Rust workspace that replaces a pile of shell/Python glue on a low-power Arch Linux
Wayland box (originally a PS4 running Arch, 8-core Jaguar, shared 1 GB VRAM) with a
few small native binaries, plus a Docker setup to run them in a container against the
host Wayland socket.

## What it demonstrates

- **`wandesk-kernel`** (`crates/wandesk-rs`): a single-binary HTTP backend for a local
  "AI desktop": app registry scanned from `apps/<id>/app.json`, per-app HMAC tokens,
  SQLite state, static UI serving, and an OpenAI-compatible Responses/Chat client.
- **`ps4-wayland-pack`** (`crates/ps4-wayland-utils`): one multi-call binary (busybox
  style, dispatched on `argv[0]`) for screenshots/recording, pointer and keyboard input
  routing (USB dongle vs. phone BLE HID), HDMI recovery and a small FFIO worker pool.
- **`wayland-desk`** (`crates/wayland-desk-gpui`): a dependency-light desktop panel with a
  `gpui`-style declarative API rendered through GTK4/Cairo via FFI; event-driven, aims
  for a steady 60 fps and near-zero idle cost.
- **`ps4ctl`** (`crates/ps4ctl`): resource control for a weak machine: CPU-cluster
  pinned builds, cgroup-limited units and pipelines, systemd user-session tuning, an
  outbound network policy audit, a `new4://<realm>/<node>/files/<name>` link registry
  over SSH, and an on-demand remote k3s driver.
- **`learnboard`** (`crates/learnboard`): compiles transcript/OCR JSON into static,
  offline HTML study boards (clickable transcript, slide timeline, cloze quiz).

## How it works

All crates share one Cargo workspace (edition 2024). Heavy work is pinned to one CPU
cluster and the UI to the other; config lives in env vars and in JSON registries under
`~/.config/ps4ctl/`, which `ps4ctl init` / `ps4ctl link init` / `ps4ctl net init` write
with placeholder values. Remote nodes are referred to by SSH alias only (`mini-node`,
`workstation`); define them in `~/.ssh/config`.

## Run it

```sh
cp .env.example .env            # fill in placeholders (API key, BLE MAC, ...)
set -a; . ./.env; set +a

cargo build --workspace --release
./target/release/wandesk-kernel         # backend on $WANDESK_PORT
./target/release/ps4-wayland-pack status
./target/release/ps4ctl status
./target/release/ps4ctl link init && ./target/release/ps4ctl link ls
./target/release/learnboard build <data_dir> <out_dir>
```

Container (needs a running Wayland compositor and Docker/Compose):

```sh
docker compose -f compose.wayland.yaml up --build
# or, with a custom docker wrapper:
PS4_DOCKER=docker ./wayland-docker-run.sh build-image
PS4_DOCKER=docker ./wayland-docker-run.sh
```

`compose.wayland.yaml` mounts paths under `/home/user`; adjust them to your home.

## Notes

- Hardware-specific bits (a particular USB keyboard name, HDMI-A-1 output, `/dev/dri`)
  are hard-coded for the original test box; treat them as examples.
- The GTK4/Cairo renderer links against the system libraries via FFI (`build.rs`).
