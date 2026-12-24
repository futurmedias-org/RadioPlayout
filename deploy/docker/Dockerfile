# Image du serveur d'antenne Radio Playout, construite depuis les sources (contexte : racine du dépôt). Utilisée par Docker Compose
# (deploy/docker/docker-compose.yml) et par le chart Helm (deploy/helm/radio-server).
#   docker build -f deploy/docker/Dockerfile -t radio-server:local .
#   docker buildx build --platform linux/amd64,linux/arm64 -f deploy/docker/Dockerfile -t <registre>/radio-server:0.6.0 --push .
#
# Arguments de construction (tous facultatifs) :
#   RADIO_VERSION          version écrite dans le binaire (-p:Version) ; vide : celle de Directory.Build.props
#   STEREOTOOL_CMD_URL     lien de téléchargement de stereo_tool_cmd (version console Linux de Stereo Tool, logiciel propriétaire de Thimeo,
#                          licence à acquérir auprès de l'éditeur) pour l'architecture de l'image. Vide (défaut) : pas de Stereo Tool dans
#                          l'image ; le chart Helm peut aussi monter le binaire depuis un volume, et Dockerfile.stereotool l'ajoute depuis
#                          un fichier local.
#   STEREOTOOL_CMD_SHA256  empreinte SHA-256 attendue du binaire, vérifiée si donnée (vivement conseillé)
# Lien protégé par identifiants : secret BuildKit au format .netrc, jamais en argument (les arguments restent dans l'historique de l'image) :
#   docker buildx build --secret id=stereotool_netrc,src=$HOME/.netrc --build-arg STEREOTOOL_CMD_URL=… -f deploy/docker/Dockerfile .
# Une image qui contient stereo_tool_cmd ne se publie que dans un registre privé (licence de Thimeo).

# Étage 1 : compilation et publication (dépendante du framework : l'image d'exécution fournit .NET 8).
FROM --platform=$BUILDPLATFORM mcr.microsoft.com/dotnet/sdk:8.0-bookworm-slim AS build
ARG TARGETARCH
ARG RADIO_VERSION=""
WORKDIR /src
# Projets d'abord : la restauration NuGet reste en cache tant qu'aucun .csproj ne change.
COPY RadioPlayout.sln Directory.Build.props ./
COPY src/Shared/Radio.Audio/Radio.Audio.csproj src/Shared/Radio.Audio/
COPY src/Shared/Radio.Automation/Radio.Automation.csproj src/Shared/Radio.Automation/
COPY src/Shared/Radio.Contracts/Radio.Contracts.csproj src/Shared/Radio.Contracts/
COPY src/Server/Radio.Server.Data/Radio.Server.Data.csproj src/Server/Radio.Server.Data/
COPY src/Server/Radio.Server.Core/Radio.Server.Core.csproj src/Server/Radio.Server.Core/
COPY src/Server/Radio.Server.Encoders/Radio.Server.Encoders.csproj src/Server/Radio.Server.Encoders/
COPY src/Server/Radio.Server.Api/Radio.Server.Api.csproj src/Server/Radio.Server.Api/
COPY src/Server/Radio.Server.Host/Radio.Server.Host.csproj src/Server/Radio.Server.Host/
RUN arch=$([ "$TARGETARCH" = "arm64" ] && echo arm64 || echo x64) \
    && dotnet restore src/Server/Radio.Server.Host/Radio.Server.Host.csproj -r linux-$arch
COPY src/Shared/ src/Shared/
COPY src/Server/ src/Server/
RUN arch=$([ "$TARGETARCH" = "arm64" ] && echo arm64 || echo x64) \
    && dotnet publish src/Server/Radio.Server.Host/Radio.Server.Host.csproj -c Release -r linux-$arch --self-contained false --no-restore -o /out \
        ${RADIO_VERSION:+-p:Version=$RADIO_VERSION}

# Étage 2 (facultatif) : stereo_tool_cmd téléchargé et vérifié quand STEREOTOOL_CMD_URL est donné ; sinon /out reste vide.
FROM debian:bookworm-slim AS stereotool
ARG STEREOTOOL_CMD_URL=""
ARG STEREOTOOL_CMD_SHA256=""
RUN --mount=type=secret,id=stereotool_netrc,required=false \
    set -eu; mkdir -p /out; \
    if [ -z "$STEREOTOOL_CMD_URL" ]; then echo "STEREOTOOL_CMD_URL vide : image sans stereo_tool_cmd"; exit 0; fi; \
    apt-get update; apt-get install -y --no-install-recommends ca-certificates curl; rm -rf /var/lib/apt/lists/*; \
    netrc=""; if [ -s /run/secrets/stereotool_netrc ]; then netrc="--netrc-file /run/secrets/stereotool_netrc"; fi; \
    curl -fsSL --retry 3 $netrc -o /out/stereo_tool_cmd "$STEREOTOOL_CMD_URL"; \
    if [ -n "$STEREOTOOL_CMD_SHA256" ]; then echo "$STEREOTOOL_CMD_SHA256  /out/stereo_tool_cmd" | sha256sum -c -; \
    else echo "AVERTISSEMENT : STEREOTOOL_CMD_SHA256 vide, binaire non vérifié ($(sha256sum /out/stereo_tool_cmd | cut -d' ' -f1))"; fi; \
    if [ "$(head -c 4 /out/stereo_tool_cmd | tail -c 3)" != "ELF" ]; then \
        echo "le fichier téléchargé n'est pas un exécutable Linux (archive, page HTML ?) : donner le lien du binaire lui-même" >&2; exit 1; fi; \
    chmod 0755 /out/stereo_tool_cmd

# Étage 3 : exécution. ASP.NET Core (API) + ffmpeg de Debian (décodage, encodeurs, logger d'antenne) + tzdata (fuseau des stations) ;
# prlimit (util-linux) et nice (coreutils), présents dans l'image de base, servent au lancement de Stereo Tool (ADR-0041).
FROM mcr.microsoft.com/dotnet/aspnet:9.0-bookworm-slim
# Utilisateur « radio » à UID / GID fixes 999 : le fsGroup du chart Helm et un chown sur l'hôte visent toujours le même compte.
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg tzdata && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 999 radio \
    && useradd --system --uid 999 --gid radio --home-dir /var/lib/radio-server --no-create-home --shell /usr/sbin/nologin radio \
    && mkdir -p /var/lib/radio-server/voicetracks /var/lib/radio-server/logger /var/lib/radio-server/updates /var/lib/radio-server/tls \
       /var/lib/radio-server/stereotool /var/log/radio-server /srv/audio /opt/stereotool \
    && chown -R radio:radio /var/lib/radio-server /var/log/radio-server \
    && chmod 0700 /var/lib/radio-server/tls /var/lib/radio-server/stereotool
WORKDIR /app
COPY --from=build /out/ ./
COPY --from=stereotool /out/ /opt/stereotool/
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
    DOTNET_gcServer=1 \
    DOTNET_GCHeapCount=2 \
    DOTNET_GCgen0size=0x2000000 \
    DOTNET_CLI_TELEMETRY_OPTOUT=1 \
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
