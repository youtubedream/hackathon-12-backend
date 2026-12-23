FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates ethtool iproute2 nftables tcpdump util-linux \
    && rm -rf /var/lib/apt/lists/*

FROM rust:1.92-bookworm AS build
WORKDIR /project
COPY Cargo.toml Cargo.lock ./
COPY src ./src
# COPY preserves mtimes. Rebuild the local crate even if a local source file
# is older than a previous build in the shared Cargo target cache.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/project/target,sharing=locked \
    cargo clean --release --package santa-controller && \
    cargo build --release --locked --bins && \
    cp target/release/santa-controller target/release/santa-lab /usr/local/bin/

FROM runtime
COPY src/topology.json /opt/santa/default.json
COPY --from=build /usr/local/bin/santa-controller /usr/local/bin/santa-lab /usr/local/bin/
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/santa-controller"]
