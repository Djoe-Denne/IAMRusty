# syntax=docker/dockerfile:1
FROM node:26.13.1-bookworm-slim@sha256:0042e17d232a87a2cd485be1da7900fca4d10a4ad11b29e9285da1d2e54798c9 AS frontend
WORKDIR /build
COPY web/package.json web/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --ignore-scripts
COPY web/index.html web/vite.config.ts web/tsconfig.json ./
COPY web/tooling/import-boundaries.ts ./tooling/
COPY web/src/ ./src/
RUN npm run build

FROM rust:1.94-slim-bookworm AS server
WORKDIR /build
COPY runtime/web/Cargo.toml runtime/web/Cargo.lock ./
COPY runtime/web/src/ ./src/
RUN --mount=type=cache,target=/usr/local/cargo/registry cargo build --locked --release

FROM debian:bookworm-slim AS runtime
WORKDIR /app
COPY --from=server /build/target/release/aiforall-web /app/aiforall-web
COPY --from=frontend /build/dist /app/dist
ENV AIFORALL_WEB_DIST=/app/dist AIFORALL_WEB_BIND=0.0.0.0:8085
EXPOSE 8085
USER 1000:1000
ENTRYPOINT ["/app/aiforall-web"]
