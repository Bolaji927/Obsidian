# OpenBoard sync server: the web app and API in one small image.
#   docker build -t openboard .
#   docker run -p 7420:7420 -v openboard-data:/data openboard
# Data lives in /data (OpenBoard.sqlite plus daily JSON backups in /data/Backups).

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p openboard-server -p openboard-core --bin openboard-server --bin openboard \
    && mkdir -p /out/data \
    && cp target/release/openboard-server target/release/openboard /out/

FROM gcr.io/distroless/cc-debian12:nonroot
LABEL org.opencontainers.image.title="OpenBoard server" \
      org.opencontainers.image.description="OpenBoard: a project manager for one person. Web app, API, and live sync." \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.source="https://github.com/Bolaji927/Obsidian"
COPY --from=build /out/openboard-server /out/openboard /usr/local/bin/
COPY --from=build --chown=568:568 /out/data /data
ENV OPENBOARD_STORE=/data/OpenBoard.sqlite \
    OPENBOARD_LISTEN=0.0.0.0:7420
# TrueNAS apps run as the "apps" user (568); any user that owns /data works.
USER 568:568
VOLUME /data
EXPOSE 7420
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s CMD ["/usr/local/bin/openboard-server", "--healthcheck"]
ENTRYPOINT ["/usr/local/bin/openboard-server"]
