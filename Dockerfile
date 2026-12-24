# syntax=docker/dockerfile:1

FROM --platform=$BUILDPLATFORM node:24-trixie-slim AS web
WORKDIR /src
COPY web-shared/ web-shared/
COPY dashboard/package.json dashboard/package-lock.json dashboard/.npmrc dashboard/
COPY webmail/package.json webmail/package-lock.json webmail/.npmrc webmail/
RUN (cd dashboard && npm ci --ignore-scripts) && (cd webmail && npm ci --ignore-scripts)
COPY dashboard/ dashboard/
COPY webmail/ webmail/
RUN (cd dashboard && npm run build) && (cd webmail && npm run build)

FROM --platform=$BUILDPLATFORM rust:1.100.0-slim-trixie AS server
ARG BUILDARCH
ARG TARGETARCH
ARG CARGO_AUDITABLE_VERSION=0.7.8
WORKDIR /src
RUN case "$TARGETARCH" in \
      amd64) triple=x86_64-unknown-linux-gnu; compiler="gcc-x86-64-linux-gnu libc6-dev-amd64-cross" ;; \
      arm64) triple=aarch64-unknown-linux-gnu; compiler="gcc-aarch64-linux-gnu libc6-dev-arm64-cross" ;; \
      *) echo "no build for $TARGETARCH" >&2; exit 1 ;; \
    esac \
 && if [ "$TARGETARCH" != "$BUILDARCH" ]; then \
      apt-get update && apt-get install -y --no-install-recommends $compiler && rm -rf /var/lib/apt/lists/*; \
    fi \
 && rustup target add "$triple" \
 && echo "$triple" > /target-triple \
 && cargo install --locked "cargo-auditable@$CARGO_AUDITABLE_VERSION"
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
ARG VERSION=
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc
RUN triple=$(cat /target-triple) \
 && EGGMAIL_BUILD_VERSION="$VERSION" cargo auditable build --release --locked --target "$triple" -p eggmail-server --bin mta \
 && mkdir -p /out /seed/data \
 && cp "target/$triple/release/mta" /out/mta

FROM gcr.io/distroless/cc-debian13
ARG VERSION=0.0.0-dev
ARG REVISION=unknown
LABEL org.opencontainers.image.source="https://github.com/eggspot/EggMail" \
      org.opencontainers.image.title="EggMail" \
      org.opencontainers.image.description="Open-source mail server: sending, mailboxes, webmail and an API" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"
WORKDIR /app
COPY LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICE[S].txt /licenses/
COPY --from=server /out/mta /app/mta
COPY --from=web /src/dashboard/dist/ /app/wwwroot/
COPY --from=web /src/webmail/dist/ /app/wwwroot/mail/
COPY --from=server --chown=1654:1654 /seed/data /data
EXPOSE 5587 4465 2525 2526 4993 8080 8443 80
VOLUME ["/data"]
USER 1654:1654
ENTRYPOINT ["/app/mta"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --start-interval=2s --retries=3 CMD ["/app/mta", "--healthcheck"]
