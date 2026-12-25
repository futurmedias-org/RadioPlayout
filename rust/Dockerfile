# Image du serveur d'antenne en Rust (contexte : racine du dépôt). Mêmes dossiers, ports, variables et utilisateur que l'image C#
# (deploy/docker/Dockerfile) : Docker Compose et le chart Helm l'acceptent telle quelle.
#   docker build -f rust/Dockerfile -t radio-server-rust:local .
#   SERVER_IMAGE=radio-server-rust:local docker compose up -d --no-build     (dans deploy/docker)

# Étage 1 : compilation. Même Debian que l'image d'exécution : la glibc est la même.
FROM rust:1-slim-bookworm AS build
# La version de rust/rust-toolchain.toml, sans clippy ni rustfmt.
ENV RUSTUP_TOOLCHAIN=1.101.0
RUN rustup toolchain install $RUSTUP_TOOLCHAIN --profile minimal
WORKDIR /src
COPY . .
WORKDIR /src/rust
RUN cargo build --release --locked -p radio-server-host
# Textes de licence des bibliothèques liées au programme : ils l'accompagnent dans l'image.
RUN apt-get update && apt-get install -y --no-install-recommends python3 && python3 tools/notices.py --texts /src/LICENCES-TIERS.txt

# Étage 2 : exécution. ffmpeg de Debian (décodage, encodeurs, logger d'antenne), tzdata (fuseau des stations), certificats racine (S3, webhooks) ;
# prlimit (util-linux) et nice (coreutils), présents dans l'image de base, servent au lancement de Stereo Tool (ADR-0041).
FROM debian:bookworm-slim
# Utilisateur « radio » à UID / GID fixes 999 : le fsGroup du chart Helm et un chown sur l'hôte visent toujours le même compte.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates ffmpeg tzdata && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 999 radio \
    && useradd --system --uid 999 --gid radio --home-dir /var/lib/radio-server --no-create-home --shell /usr/sbin/nologin radio \
    && mkdir -p /var/lib/radio-server/voicetracks /var/lib/radio-server/logger /var/lib/radio-server/updates /var/lib/radio-server/tls \
       /var/lib/radio-server/stereotool /var/log/radio-server /srv/audio /opt/stereotool \
    && chown -R radio:radio /var/lib/radio-server /var/log/radio-server \
    && chmod 0700 /var/lib/radio-server/tls /var/lib/radio-server/stereotool
WORKDIR /app
COPY --from=build /src/rust/target/release/radio-server /src/LICENCES-TIERS.txt /src/LICENSE ./
# Valeurs par défaut des dossiers et ports (référence : docs/configuration.md) ; tout se surcharge par l'environnement.
ENV RADIO_DB_PROVIDER=mariadb \
    RADIO_API_PORT=8080 \
    RADIO_API_BIND=0.0.0.0 \
    RADIO_PROBE_PORT=8081 \
    RADIO_FFMPEG=/usr/bin/ffmpeg \
    RADIO_VT_ROOT=/var/lib/radio-server/voicetracks \
    RADIO_LOGGER_ROOT=/var/lib/radio-server/logger \
    RADIO_UPDATES_ROOT=/var/lib/radio-server/updates \
    RADIO_TLS_DIR=/var/lib/radio-server/tls \
    RADIO_STEREOTOOL_DIR=/var/lib/radio-server/stereotool \
    RADIO_Logging__Directory=/var/log/radio-server \
    HOME=/var/lib/radio-server \
    PATH=/app:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
    TZ=Europe/Paris
VOLUME ["/var/lib/radio-server", "/var/log/radio-server"]
# 8080 API en clair, 8443 API chiffrée (RADIO_API_TLS=auto), 8081 sondes (/healthz/live, /healthz/ready ; rien d'autre).
EXPOSE 8080 8443 8081
USER 999:999
# Santé (Compose, docker run) : la sonde de vivacité sur le port des sondes (bash est présent dans l'image, pas curl).
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --retries=3 \
  CMD bash -c 'exec 3<>/dev/tcp/127.0.0.1/${RADIO_PROBE_PORT:-8081} && printf "GET /healthz/live HTTP/1.0\r\nHost: localhost\r\n\r\n" >&3 && head -1 <&3 | grep -q " 200 "'
ENTRYPOINT ["/app/radio-server"]
# Station tenue : RADIO_STATION (ou « run <code> »).
CMD ["run"]
