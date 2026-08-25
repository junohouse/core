# The controller, in a container.
#
#   docker build -f core/Dockerfile -t juno-core .
#   docker run --rm -p 7420:7420 -p 7421:7421 -v juno-data:/var/lib/juno juno-core
#
# Then http://localhost:7420/health for the controller, and the configurator at
# http://localhost:7421/ui. Two ports because two processes: `junod` serves the API and no
# pages at all, and `juno-ui` serves the configurator and forwards everything else to it.
#
# The build context is the directory holding the repos, not `core/` — `driver-sdk` and `osd`
# are built from it too. Both have to be checked out beside `core` for a build to succeed.
#
# Drivers are not baked in. Normally the controller fetches its own from the registry:
#
#   docker exec <container> junod install roku.tv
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
COPY core/ui/package.json core/ui/package-lock.json ./
RUN npm ci
COPY core/ui ./
RUN npm run build

# --------------------------------------------------------------------------------------
# The on-screen display
# --------------------------------------------------------------------------------------
# Not for a Pi — that ships as its own card image, from `pi-osd-os`. This copy is for the
# configurator: its Navigator pane frames the real navigator so a room's launcher can be
# arranged in front of the screen it will appear on, and the only thing that looks like that
# screen is that screen. Built here rather than copied from a `dist` on somebody's disk, for
# the same reason the configurator is: a bundle nobody can see the age of is the expensive
# kind of wrong.
#
# From the build context like `driver-sdk`, so the whole image comes out of one checkout of
# the repos side by side.
FROM node:24-bookworm-slim AS osd
WORKDIR /osd
COPY osd/package.json osd/package-lock.json ./
RUN npm ci
COPY osd ./
RUN npm run build

# --------------------------------------------------------------------------------------
# Build
# --------------------------------------------------------------------------------------
# Keep deploy builds reproducible; update this digest deliberately with the Rust toolchain.
FROM rust:1-bookworm@sha256:e70e2eec3d495fd5c8e0be74adda86507dfac7f51a724fbf9813ff59b2b247c7 AS build
WORKDIR /src
ARG CARGO_BUILD_JOBS=4

# `rusqlite` builds SQLite from source and `ring` compiles C, so a toolchain is not optional.
RUN apt-get update \
 && apt-get install -y --no-install-recommends build-essential \
 && rm -rf /var/lib/apt/lists/*

# Dependencies first, against a stub main, so editing core does not re-download and rebuild
# the whole tree. rustls, bundled SQLite and zip are several minutes on their own.
COPY core/Cargo.toml core/Cargo.lock ./
COPY driver-sdk /driver-sdk
RUN mkdir -p src \
 && echo 'fn main() {}' > src/main.rs \
 && echo '' > src/lib.rs \
 && cargo build --release --jobs "$CARGO_BUILD_JOBS" \
 && rm -rf src

COPY core/src ./src
# Cargo skips a rebuild when only mtimes moved, and the stub above left one behind. Touching
# the real sources is what stops the stub binary being what ships.
RUN touch src/main.rs src/lib.rs \
 && cargo build --release --jobs "$CARGO_BUILD_JOBS" --bin junod --bin juno-ui

# The packager, for the stage below. It validates every manifest against the real proxy
# contracts and refuses to write an archive that would not install, so a protocol stack that has
# drifted from the contracts fails the image build rather than a house.
RUN cargo install --locked --features pack --path /driver-sdk --bin junodrv --root /usr/local

# --------------------------------------------------------------------------------------
# The protocol stacks that ship with the controller
# --------------------------------------------------------------------------------------
#
# Zigbee and Z-Wave are not optional extras, and a controller that arrives without them is a
# controller somebody has to go and find two packages for. Worse, they were removable: the
# Drivers page's Trash button deletes the package, and a house lost both stacks and every device
# behind them in one afternoon with nothing but seven fewer files to show for it. Installed from
# here they are `bundled`, which `Runtime::remove_driver` refuses — and there would be nothing to
# delete anyway, because the file is in the image rather than in the house.
#
# From the build context, exactly as `driver-sdk` already is, so there are no submodules to
# forget to update: whatever is checked out beside `core` is what ships. A build without those
# checkouts fails here rather than producing a controller that quietly has no radio support.
#
# `core/fetch-drivers.sh` is what puts them there — it clones what is missing beside this repo and
# never touches a checkout of its own. `run.sh` calls it, so a developer's machine is arranged by
# using it; a machine that only ever builds images wants it run once, and then every build after
# that finds them.
FROM node:24-bookworm-slim AS drivers
WORKDIR /build
COPY --from=build /usr/local/bin/junodrv /usr/local/bin/junodrv

# `bundledDependencies` in its package.json is what carries herdsman into the archive — see
# `Package::build`. Without the install the adapter ships as source that cannot start.
COPY core-zigbee ./core-zigbee
RUN cd core-zigbee && npm ci --omit=dev --no-audit --no-fund

COPY core-zwave ./core-zwave
RUN cd core-zwave && npm ci --omit=dev --no-audit --no-fund

# Media Core is the third of them: one house has one, beside Zigbee Core and Z-Wave Core. It
# depends on nothing off npm — the thing it drives is a container the controller runs — so there
# is no install step here, only the pack below.
COPY core-media ./core-media

RUN mkdir -p /pkg \
 && junodrv pack core-zigbee --out /pkg \
 && junodrv pack core-zwave --out /pkg \
 && junodrv pack core-media --out /pkg \
 && ls -la /pkg

# --------------------------------------------------------------------------------------
# Run
# --------------------------------------------------------------------------------------
FROM node:24-bookworm-slim
LABEL org.opencontainers.image.source=https://github.com/junohouse/core

# ca-certificates so the controller can verify the driver registry. curl is for the
# healthcheck below. Node is the runtime for protocol adapters such as Juno Zigbee; keeping it
# in this final image lets those supervised adapter processes start beside the controller.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*

COPY --from=build /src/target/release/junod /usr/local/bin/junod
COPY --from=build /src/target/release/juno-ui /usr/local/bin/juno-ui
COPY core/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
# The proxy contracts are compiled in, from driver-sdk — there is nothing to copy here any
# more. JUNO_PROXIES still overrides them with a directory, which is for editing a contract
# against a running container; set in the image it would only be a path that has to exist.

# The configurator is served from disk, not compiled in, and by `juno-ui` rather than by the
# controller. Without a directory here `/ui` answers 404 with the path it looked in, which is
# a legible complaint rather than a blank page.
COPY --from=ui /ui/dist /app/ui
ENV JUNO_UI=/app/ui

# And the on-screen display, which `juno-ui` serves at `/osd` for the Navigator pane to frame.
# Without it that pane is an empty rectangle, and nothing on it says why — the pane is the
# screen and has no chrome to complain in.
COPY --from=osd /osd/dist /app/osd
ENV JUNO_OSD=/app/osd

# The stacks the controller ships with. Owned by the image and outside the house volume, so a
# container replacement brings the current build and a house that has been through the Drivers
# page still has Zigbee. `--bundled-drivers` reads this directory before the one in the volume,
# and `Runtime::remove_driver` refuses anything that came from it.
COPY --from=drivers /pkg /usr/lib/juno/drivers

# Which catalog this controller follows. Anonymous by default — no token in someone's house.
# Override to point at a staging catalog without rebuilding:
#
#   docker run -e JUNO_REGISTRY=https://staging.juno.house ... juno-core
ENV JUNO_REGISTRY=https://driver.juno.house

# The house lives here: three SQLite files, the unpacked plugins, and any drivers installed
# from the registry. One volume so a container can be replaced without losing the install.
RUN useradd --system --create-home --home-dir /var/lib/juno juno \
 && mkdir -p /var/lib/juno/drivers \
 && chown -R juno:juno /var/lib/juno
USER juno
VOLUME ["/var/lib/juno"]
WORKDIR /var/lib/juno

EXPOSE 7420 7421
# Both, because either one down makes the container useless: the check reaches the API through
# the configurator's own proxy, so it fails if the controller is down, if the page server is
# down, or if the forwarding between them has stopped working.
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=5 \
  CMD curl -fsS http://127.0.0.1:7420/health && curl -fsS http://127.0.0.1:7421/health || exit 1

# Starts both. Arguments below are the controller's — see docker-entrypoint.sh.
ENTRYPOINT ["docker-entrypoint.sh"]
CMD ["--addr", "0.0.0.0:7420", "--data", "/var/lib/juno", "--drivers", "/var/lib/juno/drivers"]
