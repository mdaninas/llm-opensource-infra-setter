FROM rust:bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends cmake && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
COPY static/ static/
# Cache dependensi antar-pembaruan. Kompilasi ulang aset rust-embed setiap kali
# layer source berubah, termasuk ketika git pull hanya memperbarui static/.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/app/target,sharing=locked \
    touch src/main.rs && cargo build --release --locked --bin llm-dashboard \
    && cp target/release/llm-dashboard /usr/local/bin/llm-dashboard

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
    && install -d -o 10001 -g 10001 -m 700 /data
COPY --from=build /usr/local/bin/llm-dashboard /usr/local/bin/
ENV BIND=0.0.0.0:8080 DATA_DIR=/data
USER 10001:10001
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/llm-dashboard"]
