# The controller, in a container.
#
#   docker build -t juno-core .
#   docker run --rm -p 7420:7420 -v juno-data:/var/lib/juno juno-core
#
# Then http://localhost:7420/health, or the configurator at http://localhost:7420/ui.
#
# Drivers are not baked in. Normally the controller fetches its own from the registry:
#
#   docker exec <container> junod --proxies /app/proxies install roku.tv
#
# Anything dropped in the mounted drivers directory is also loaded at start — a packaged
# `.junodrv`, or a driver's own source directory while you are writing it. Either way it is
# marked `sideloaded`: a local build is not one anybody certified.
#
# Discovery needs to see the LAN, which a bridged container cannot. Add `--network host` for
# mDNS, SSDP and SDDP to find anything.

# --------------------------------------------------------------------------------------
# The configurator
# --------------------------------------------------------------------------------------
FROM node:24-bookworm-slim AS ui
WORKDIR /ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci
COPY ui ./
RUN npm run build

# --------------------------------------------------------------------------------------
# Build
# --------------------------------------------------------------------------------------
FROM rust:1-bookworm AS build
WORKDIR /src

# `rusqlite` builds SQLite from source and `ring` compiles C, so a toolchain is not optional.
# git is here because the SDK is a git dependency, not a crates.io one.
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential git \
 && rm -rf /var/lib/apt/lists/*

# Dependencies first, against a stub main, so editing core does not re-download and rebuild
# the whole tree. rustls, bundled SQLite and zip are several minutes on their own.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src \
 && echo 'fn main() {}' > src/main.rs \
 && echo '' > src/lib.rs \
 && cargo build --release \
 && rm -rf src

COPY src ./src
# Cargo skips a rebuild when only mtimes moved, and the stub above left one behind. Touching
# the real sources is what stops the stub binary being what ships.
RUN touch src/main.rs src/lib.rs && cargo build --release --bin junod

# --------------------------------------------------------------------------------------
# Run
# --------------------------------------------------------------------------------------
FROM debian:bookworm-slim
LABEL org.opencontainers.image.source=https://github.com/junohouse/core

# ca-certificates so the controller can verify the driver registry. curl is for the
# healthcheck below and nothing else.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*

COPY --from=build /src/target/release/junod /usr/local/bin/junod
# The proxy contracts are read at runtime, not compiled in — `ProxyRegistry::bundled()`
# resolves a path from the machine that *built* the binary, which is never this one.
COPY proxies /app/proxies
ENV JUNO_PROXIES=/app/proxies

# The configurator is served from disk, not compiled in — `serve_ui` looks for a directory,
# and without one `/ui` is simply not a route, which reads as a broken build rather than a
# missing asset.
COPY --from=ui /ui/dist /app/ui
ENV JUNO_UI=/app/ui

# Which catalog this controller follows. GitHub Pages on the public artifacts repo by
# default — free and anonymous. Override to point at a staging catalog, or at a custom domain
# later, without rebuilding:
#
#   docker run -e JUNO_REGISTRY=https://registry.juno.house ... juno-core
ENV JUNO_REGISTRY=https://juno-certified-drivers.github.io/artifacts

# Dev mode, on by default *here and only here*. There is no hardware in a container, so core
# synthesises a driver for every proxy contract — a Dummy Light that dims, a Dummy Motion
# Sensor you can trip from the configurator — and a whole house can be laid out and its rules
# watched firing before a single bulb exists. See src/driver/dummy.rs.
#
# A controller in someone's house must not offer these: a Dummy Lock that reports itself
# locked is worse than no lock at all. Hence an image default rather than a code one.
#
#   docker run -e JUNO_DEV=0 ... juno-core
ENV JUNO_DEV=1

# The house lives here: three SQLite files, the unpacked plugins, and any drivers installed
# from the registry. One volume so a container can be replaced without losing the install.
RUN useradd --system --create-home --home-dir /var/lib/juno juno \
 && mkdir -p /var/lib/juno/drivers \
 && chown -R juno:juno /var/lib/juno
USER juno
VOLUME ["/var/lib/juno"]
WORKDIR /var/lib/juno

EXPOSE 7420
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=5 \
  CMD curl -fsS http://127.0.0.1:7420/health || exit 1

# 0.0.0.0, not the 127.0.0.1 default: a loopback bind inside a container is reachable by
# nothing, which looks exactly like a crash from the outside.
ENTRYPOINT ["junod", "--proxies", "/app/proxies", "run"]
CMD ["--addr", "0.0.0.0:7420", "--data", "/var/lib/juno", "--drivers", "/var/lib/juno/drivers"]
