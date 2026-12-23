FROM rust:1.92-bookworm AS lab-client
WORKDIR /controller
COPY controller/Cargo.toml controller/Cargo.lock ./
COPY controller/src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/controller/target,sharing=locked \
    cargo clean --release --package santa-controller && \
    cargo build --release --locked --bin santa-controller && \
    cp target/release/santa-controller /usr/local/bin/

# The game (Stanter net) is built from a pinned commit of the frontend repository
# into one self-contained HTML file. Bump GAME_REF to ship a newer game.
FROM node:22-bookworm-slim AS game
ARG GAME_REPO=https://github.com/youtubedream/hackathon-12.git
ARG GAME_REF=ce63d6529b5a71089488be299e0c29f24868acde
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates \
    && rm -rf /var/lib/apt/lists/*
RUN git init -q /game && git -C /game fetch -q --depth 1 "$GAME_REPO" "$GAME_REF" \
    && git -C /game checkout -q FETCH_HEAD
WORKDIR /game/santa-network
RUN mkdir /out && node build.cjs /out/index.html

FROM node:22-bookworm-slim AS build
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci
COPY tsconfig.json ./
COPY src ./src
RUN npm run build

FROM node:22-bookworm-slim
ENV NODE_ENV=production
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci --omit=dev && npm cache clean --force
COPY --from=build /app/dist ./dist
COPY --from=game /out/index.html ./public/index.html
COPY --from=lab-client /usr/local/bin/santa-controller /usr/local/bin/
COPY controller/src/topology.json /opt/santa/default.json
ENV CONTROLLER_BIN=/usr/local/bin/santa-controller
USER node
EXPOSE 3000
CMD ["node", "dist/index.js"]
