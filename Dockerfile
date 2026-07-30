# The controller, in a container.
#
#   docker build -t juno-core .
#   docker run --rm -p 7420:7420 -v juno-data:/var/lib/juno juno-core
#
# Then http://localhost:7420/health, or the configurator at http://localhost:7420/ui.
#
# Drivers are not baked in. Three ways to get some:
#
#   # 1. Let the controller fetch them. Nothing mounted.
#   docker exec <container> junod --proxies /app/proxies install roku.tv --out /var/lib/juno/drivers
#
#   # 2. Mount packaged .junodrv files.
#   docker run --rm -p 7420:7420 -v ./dist:/var/lib/juno/drivers:ro juno-core
#
#   # 3. Working on a driver: mount its source directory. No packing, no copying — `cargo
#   #    build` for linux and restart the container. Loaded as `sideloaded`, because a local
#   #    build is exactly that.
#   docker run --rm -p 7420:7420 -v ~/Juno/drivers:/var/lib/juno/drivers:ro juno-core
#
# Discovery needs to see the LAN, which a bridged container cannot. Add `--network host` for
# mDNS, SSDP and SDDP to find anything.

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

# Which catalog this controller follows. GitHub Pages on the public artifacts repo by
# default — free and anonymous. Override to point at a staging catalog, or at a custom domain
# later, without rebuilding:
#
#   docker run -e JUNO_REGISTRY=https://registry.juno.house ... juno-core
ENV JUNO_REGISTRY=https://juno-certified-drivers.github.io/artifacts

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
