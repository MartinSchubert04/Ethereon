# Compila el servicio solo (sin el resto del workspace) y lo deja en una imagen vacia. El contexto es la
# raiz del repo (por Cargo.lock); que entra lo dice Dockerfile.dockerignore.
FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY services/online/Cargo.toml Cargo.lock ./
COPY services/online/src ./src
# Del Cargo.lock del repo quedan las versiones de lo que usa este paquete; lo demas se descarta.
RUN cargo build --release --bin etherm-online

FROM scratch
COPY --from=build /src/target/release/etherm-online /etherm-online
USER 65534:65534
ENV ONLINE_BIND=0.0.0.0:7740
EXPOSE 7740
ENTRYPOINT ["/etherm-online"]
