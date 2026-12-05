# syntax=docker/dockerfile:1

FROM node:24-bookworm-slim AS frontend

WORKDIR /build

# The official pnpm image only ships the standalone pnpm binary, so tools that
# spawn `node` (such as the tsc shim) cannot run. Install pnpm on a Node image.
RUN npm install -g pnpm@12.23.0

COPY frontend/package.json frontend/pnpm-lock.yaml frontend/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile

COPY frontend/ ./
RUN pnpm build

FROM rust:1.100.0-bookworm AS builder

# aws-lc-sys (the rustls crypto provider) builds its C sources with CMake.
RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake \
    && rm -rf /var/lib/apt/lists/*

RUN cat > /usr/local/cargo/config.toml <<'EOF'
[source.crates-io]
replace-with = 'rsproxy-sparse'
[source.rsproxy]
registry = "https://rsproxy.cn/crates.io-index"
[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"
[registries.rsproxy]
index = "https://rsproxy.cn/crates.io-index"
[net]
git-fetch-with-cli = true
EOF

WORKDIR /build

COPY Cargo.toml Cargo.lock ./
COPY sauron sauron
COPY migration migration
COPY nazgul nazgul

# Build only the service binary; cargo, the registry and target directory live
# in BuildKit cache mounts so dependency artifacts survive rebuilds.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo build --locked --release -p sauron \
    && cp target/release/sauron /tmp/sauron

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --user-group --no-create-home --home-dir /app --shell /usr/sbin/nologin sauron

WORKDIR /app

COPY --from=builder /tmp/sauron /app/sauron
COPY --from=frontend /build/dist /app/assets

EXPOSE 8080

USER sauron

ENTRYPOINT ["/app/sauron"]
CMD ["run"]
