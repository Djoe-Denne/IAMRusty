# syntax=docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183
# Bake overrides this empty stage with Dockerfile.build's artifacts target.
# An omitted context must fail COPY instead of pulling an image by that name.
FROM scratch AS build-artifacts

# Preserve runtime/web's two independent build stages and input paths.
FROM node:26.13.1-bookworm-slim@sha256:0042e17d232a87a2cd485be1da7900fca4d10a4ad11b29e9285da1d2e54798c9 AS frontend
WORKDIR /build
COPY web/package.json web/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --ignore-scripts
COPY web/index.html web/vite.config.ts web/tsconfig.json ./
COPY web/tooling/import-boundaries.ts ./tooling/
COPY web/src/ ./src/
RUN npm run build

FROM rust:1.94-slim-bookworm@sha256:cf9dd0ec73e75f827fe59123fff9dc65af1a1c8363c3c31ee8d7f8ad0b6a5fb2 AS server
WORKDIR /build
COPY runtime/web/Cargo.toml runtime/web/Cargo.lock ./
COPY runtime/web/src/ ./src/
RUN --mount=type=cache,target=/usr/local/cargo/registry cargo build --locked --release

# Only the Linux amd64 non-debug manifest. Preserve the workload UID/GID
# contracts; executables stay root-owned and non-writable by the workload.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:c1d567fe26771fdc8e105374fd74518b8c0b0835854e50002155f8bf0c5b3136 AS runtime
WORKDIR /app

FROM runtime AS iam
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/iam-service /app/iam-service
EXPOSE 8443
USER 1000:1000
ENTRYPOINT ["/app/iam-service"]

FROM runtime AS hive
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/hive-service /app/hive-service
EXPOSE 8443
USER 1000:1000
ENTRYPOINT ["/app/hive-service"]

FROM runtime AS telegraph
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/telegraph-service /app/telegraph-service
COPY --link --chmod=u=rX,go=rX services/Telegraph/resources/ /app/resources/
EXPOSE 8443
USER 1000:1000
ENTRYPOINT ["/app/telegraph-service"]

FROM runtime AS manifesto
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/manifesto-service /app/manifesto-service
EXPOSE 8443
USER 1000:1000
ENTRYPOINT ["/app/manifesto-service"]

FROM runtime AS lazaret
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/lazaret-service /app/lazaret-service
EXPOSE 8080
USER 1000:1000
ENTRYPOINT ["/app/lazaret-service"]

FROM runtime AS oauth
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/oauth-connect-service /app/oauth-connect-service
EXPOSE 8443
USER 1000:1000
ENTRYPOINT ["/app/oauth-connect-service"]

FROM runtime AS work-connect
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/work-connect-service /app/work-connect-service
ENV WORK_CONNECT_CONFIG=/app/config/work-connect.toml
EXPOSE 8443
USER 1000:1000
ENTRYPOINT ["/app/work-connect-service"]

FROM runtime AS sentinel
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/sentinel-sync /app/worker
USER 1000:1000
ENTRYPOINT ["/app/worker"]

FROM runtime AS ext-authz
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/ext-authz /app/ext-authz
ENV PORT=8090
EXPOSE 8090
USER 65534:65534
ENTRYPOINT ["/app/ext-authz"]

FROM runtime AS monolith
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/oodhive-monolith /usr/local/bin/oodhive-monolith
COPY --link --chmod=u=rX,go=rX services/Telegraph/resources/ /app/resources/
EXPOSE 8443
USER 65534:65534
ENTRYPOINT ["/usr/local/bin/oodhive-monolith"]

FROM runtime AS web
COPY --link --from=server --chmod=0555 /build/target/release/aiforall-web /app/aiforall-web
COPY --link --from=frontend --chmod=u=rX,go=rX /build/dist/ /app/dist/
ENV AIFORALL_WEB_DIST=/app/dist AIFORALL_WEB_BIND=0.0.0.0:8085
EXPOSE 8085
USER 1000:1000
ENTRYPOINT ["/app/aiforall-web"]

# Each migration runs as a separate one-shot Job before application rollout.
FROM runtime AS iam-migration
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/iammigration /app/migration
USER 1000:1000
ENTRYPOINT ["/app/migration", "up"]

FROM runtime AS hive-migration
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/hivemigration /app/migration
USER 1000:1000
ENTRYPOINT ["/app/migration", "up"]

FROM runtime AS telegraph-migration
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/telegraphmigration /app/migration
USER 1000:1000
ENTRYPOINT ["/app/migration", "up"]

FROM runtime AS manifesto-migration
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/manifestomigration /app/migration
USER 1000:1000
ENTRYPOINT ["/app/migration", "up"]

FROM runtime AS lazaret-migration
COPY --link --from=build-artifacts --chmod=0555 /app/target/release/migration /app/migration
USER 1000:1000
ENTRYPOINT ["/app/migration", "up"]
