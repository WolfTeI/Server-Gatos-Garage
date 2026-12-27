# ============================================================================
# Dockerfile Multi-Stage — Server Gatos Garage (WolfTeI)
# Imagen final mínima y endurecida sin toolchain de compilación (OWASP / ISO)
# ============================================================================
FROM rust:1.85-bookworm AS builder

WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY vendor ./vendor
COPY src ./src
COPY migrations ./migrations

RUN cargo build --release

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -m -u 10001 appuser

WORKDIR /app
RUN mkdir -p /app/storage/receipts && chown -R appuser:appuser /app

COPY --from=builder /app/target/release/server-gatos-garage /usr/local/bin/server-gatos-garage

USER appuser
EXPOSE 8080

CMD ["server-gatos-garage"]
