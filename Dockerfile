FROM rust:1.93-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main(){}' > src/main.rs && cargo build --release --locked
COPY src/ src/
COPY ui/dist ui/dist
RUN touch src/main.rs && cargo build --release --locked
RUN mkdir -p /data && touch /data/.keep && chown -R 65532:65532 /data

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /app/target/release/vpn-lite /usr/local/bin/vpn-lite
COPY --from=build --chown=65532:65532 /data /data
USER nonroot
ENV VPN_BIND=0.0.0.0:3000
ENV VPN_DATA=/data
EXPOSE 3000
ENTRYPOINT ["/usr/local/bin/vpn-lite"]
