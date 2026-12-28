FROM rust:1.93-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main(){}' > src/main.rs && cargo build --release --locked
COPY src/ src/
COPY assets/ assets/
COPY ui/dist ui/dist
RUN touch src/main.rs && cargo build --release --locked
RUN mkdir -p /data && touch /data/.keep && chown -R 65532:65532 /data

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends openssh-client ca-certificates && rm -rf /var/lib/apt/lists/* && groupadd -g 65532 app && useradd -u 65532 -g 65532 -d /data -M -s /usr/sbin/nologin app
COPY --from=build /app/target/release/vpn-lite /usr/local/bin/vpn-lite
COPY --from=build /data /data
USER 65532
ENV VPN_BIND=0.0.0.0:3000
ENV VPN_DATA=/data
ENV HOME=/data
EXPOSE 3000
ENTRYPOINT ["/usr/local/bin/vpn-lite"]
