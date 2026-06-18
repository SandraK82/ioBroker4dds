# RESP-Shim Image fuer das isolierte Harness.
# Default-Features (In-Memory-Backend) — genuegt, um den js-controller ueber RESP
# zu booten. Das DDS-Backend (Feature `dds`) braucht das adjazente zerodds-Repo
# und wird separat gebaut.
FROM rust:1.88-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --bin resp-dds-server

FROM debian:bookworm-slim
COPY --from=build /src/target/release/resp-dds-server /usr/local/bin/resp-dds-server
# Prod-sichere Defaults: Domain 142, Discovery unicast/loopback (kein Multicast).
ENV DDS_DOMAIN_ID=142 \
    ZERODDS_DISCOVERY=unicast-localhost \
    RESP_BIND=0.0.0.0:63790
EXPOSE 63790
ENTRYPOINT ["resp-dds-server"]
