# syntax=docker/dockerfile:1
# Arch Linux / PS4 Wayland Desktop & Coding Pack Container (Pure Rust 120Hz GPUI + Wandesk Kernel)
# Supports native Wayland socket passthrough (`WAYLAND_DISPLAY=wayland-0`), GPU DRI (`/dev/dri`),
# PipeWire audio (`/run/user/1000/pipewire-0`), and host networking (`--network host`).

ARG RUST_BASE=rust:1-slim-bookworm@sha256:24707e70a4f1e23d9a7b25202ec43126d28a52294b96aad5c670df1fd1f1d400
FROM ${RUST_BASE} AS builder

RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    pkg-config \
    libssl-dev \
    libsqlite3-dev \
    libgtk-4-dev \
    libcairo2-dev \
    libglib2.0-dev \
    libwayland-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY crates ./crates

RUN cargo build --release --workspace

FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    bash \
    curl \
    libsqlite3-0 \
    libgtk-4-1 \
    libcairo2 \
    libglib2.0-0 \
    libwayland-client0 \
    libwayland-egl1 \
    libxkbcommon0 \
    mesa-va-drivers \
    libgl1-mesa-dri \
    wl-clipboard \
    ffmpeg \
    tesseract-ocr \
    tesseract-ocr-tur \
    && rm -rf /var/lib/apt/lists/*

ARG DEV_UID=1000
ARG DEV_GID=1000
RUN groupadd --gid "${DEV_GID}" user \
    && useradd --uid "${DEV_UID}" --gid "${DEV_GID}" --create-home user \
    && mkdir -p /run/user/1000 \
    && chown -R user:user /run/user/1000

COPY --from=builder /src/target/release/wandesk-kernel /usr/local/bin/wandesk-kernel
COPY --from=builder /src/target/release/ps4-wayland-pack /usr/local/bin/ps4-wayland-pack
COPY --from=builder /src/target/release/wayland-desk /usr/local/bin/wayland-desk

# Create multi-call symlinks for all 26 PS4/New4/FFIO Wayland utilities inside the container
RUN for tool in \
    ps4capture ps4shot ps4record ps4gif ps4-plasma-frontend ps4-switch ps4tools \
    wandesk-launch new4-move new4-pointer new4-hid-guard new4-chat-capacity \
    new4-hdmi-recover new4-ps4-session new4-route new4-workstation-room new4-cursor-dbus \
    ffio-pool ffio-recv ffio-ocr aquapod-rec5 mini-node-stream discord-proxy \
    assistant-spider assistant-input-switch assistant-touch-control; do \
      ln -sf /usr/local/bin/ps4-wayland-pack "/usr/local/bin/${tool}"; \
    done

ENV HOME=/home/user \
    USER=user \
    XDG_RUNTIME_DIR=/run/user/1000 \
    WAYLAND_DISPLAY=wayland-0 \
    GDK_BACKEND=wayland,x11 \
    QT_QPA_PLATFORM=wayland;xcb \
    MOZ_ENABLE_WAYLAND=1 \
    ELECTRON_OZONE_PLATFORM_HINT=wayland \
    WANDESK_PORT=9600

USER user
WORKDIR /home/user

EXPOSE 9600 8088

CMD ["/usr/local/bin/wayland-desk"]
