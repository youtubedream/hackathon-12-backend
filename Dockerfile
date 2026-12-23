FROM rust:1.92-bookworm AS lab-client
WORKDIR /controller
COPY controller/Cargo.toml controller/Cargo.lock ./
COPY controller/src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/controller/target,sharing=locked \
    cargo clean --release --package santa-controller && \
    cargo build --release --locked --bin santa-controller && \
    cp target/release/santa-controller /usr/local/bin/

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
COPY --from=lab-client /usr/local/bin/santa-controller /usr/local/bin/
COPY controller/src/topology.json /opt/santa/default.json
ENV CONTROLLER_BIN=/usr/local/bin/santa-controller
USER node
EXPOSE 3000
CMD ["node", "dist/index.js"]
