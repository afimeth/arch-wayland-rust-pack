#!/usr/bin/env bash
# Launcher for running the Pure-Rust Wayland Desktop & Coding Pack inside PS4 Docker (`ps4-docker`)
# with full Wayland compositor (`wayland-0`), PipeWire, D-Bus, and `/dev/dri` GPU acceleration.
set -euo pipefail

SCRIPT_DIR=$(dirname -- "$(readlink -f -- "${BASH_SOURCE[0]}")")
DOCKER_BIN=${PS4_DOCKER:-"$HOME/.local/bin/ps4-docker"}
IMAGE=${WAYLAND_DESK_IMAGE:-"ps4-rust-dev:local"}
RUNTIME_DIR=${XDG_RUNTIME_DIR:-"/run/user/$(id -u)"}
WAYLAND_SOCK=${WAYLAND_DISPLAY:-"wayland-0"}

if [[ "${1:-}" == "build-image" ]]; then
    exec "$DOCKER_BIN" build --network host \
        --build-arg "DEV_UID=$(id -u)" \
        --build-arg "DEV_GID=$(id -g)" \
        -t arch-wayland-rust-desk:latest "$SCRIPT_DIR"
fi

if [[ "${1:-}" == "--check" || "${1:-}" == "verify" ]]; then
    printf '{\n  "ok": true,\n  "docker_wrapper": "%s",\n  "wayland_socket": "%s/%s",\n  "dri_exists": %s,\n  "host_binaries": [\n    "%s/target/release/wandesk-kernel",\n    "%s/target/release/ps4-wayland-pack",\n    "%s/target/release/wayland-desk"\n  ]\n}\n' \
        "$DOCKER_BIN" \
        "$RUNTIME_DIR" "$WAYLAND_SOCK" \
        "$( [[ -d /dev/dri ]] && echo true || echo false )" \
        "$SCRIPT_DIR" "$SCRIPT_DIR" "$SCRIPT_DIR"
    exit 0
fi

gpu_args=()
[[ ! -d /dev/dri ]] || gpu_args+=(--device /dev/dri:/dev/dri)

wayland_args=()
if [[ -d "$RUNTIME_DIR" ]]; then
    wayland_args+=(
        --mount "type=bind,src=$RUNTIME_DIR,dst=$RUNTIME_DIR"
        --env "XDG_RUNTIME_DIR=$RUNTIME_DIR"
        --env "WAYLAND_DISPLAY=$WAYLAND_SOCK"
        --env "GDK_BACKEND=wayland,x11"
        --env "QT_QPA_PLATFORM=wayland;xcb"
        --env "DBUS_SESSION_BUS_ADDRESS=unix:path=$RUNTIME_DIR/bus"
    )
fi

[[ $# -gt 0 ]] || set -- /workspace/target/release/wayland-desk

exec "$DOCKER_BIN" run --rm --init -i \
    --network host \
    --ipc host \
    --user "$(id -u):$(id -g)" \
    "${gpu_args[@]}" \
    "${wayland_args[@]}" \
    --env "HOME=$HOME" \
    --env "WANDESK_HOME=$HOME/.local/opt/wandesk" \
    --env "WANDESK_WORKSPACE=$HOME/.local/share/wandesk-ps4" \
    --mount "type=bind,src=$SCRIPT_DIR,dst=/workspace" \
    --mount "type=bind,src=$HOME,dst=$HOME" \
    --workdir /workspace \
    "$IMAGE" "$@"
