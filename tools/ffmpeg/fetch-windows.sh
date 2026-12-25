#!/bin/sh
# Recupere ffmpeg.exe et ffprobe.exe pour Windows x64, variante LGPL (ni --enable-gpl ni --enable-nonfree), et les range dans tools/ffmpeg/win-x64/.
# Source : https://github.com/BtbN/FFmpeg-Builds (empreinte SHA-256 publiee avec l'archive, verifiee ici). Demande curl, et unzip ou Python.
#
# Usage : sh tools/ffmpeg/fetch-windows.sh   (serie de FFmpeg : FFMPEG_SERIES, 9.1 par defaut ; la source ne garde que les dernieres series)
set -eu

SERIES="${FFMPEG_SERIES:-9.1}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/tools/ffmpeg/win-x64"
BASE="https://github.com/BtbN/FFmpeg-Builds/releases/download/latest"
NAME="ffmpeg-n$SERIES-latest-win64-lgpl-$SERIES"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

curl -fL --retry 3 -o "$WORK/$NAME.zip" "$BASE/$NAME.zip"
curl -fL --retry 3 -o "$WORK/checksums.sha256" "$BASE/checksums.sha256"
grep " $NAME.zip\$" "$WORK/checksums.sha256" > "$WORK/attendu" || { echo "empreinte de $NAME.zip absente de la source" >&2; exit 1; }
if command -v sha256sum >/dev/null 2>&1; then (cd "$WORK" && sha256sum -c attendu); else (cd "$WORK" && shasum -a 256 -c attendu); fi

# Git Bash n'a pas toujours unzip ; Python est la sur les machines de CI Windows.
if command -v unzip >/dev/null 2>&1; then unzip -q -o "$WORK/$NAME.zip" -d "$WORK"; else (cd "$WORK" && python -m zipfile -e "$NAME.zip" .); fi
mkdir -p "$OUT"
cp "$WORK/$NAME/bin/ffmpeg.exe" "$WORK/$NAME/bin/ffprobe.exe" "$OUT/"
cp "$WORK/$NAME/LICENSE.txt" "$OUT/LICENSE.txt"
echo "FFmpeg $SERIES (LGPL) pose dans $OUT"
