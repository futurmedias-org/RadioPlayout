#!/bin/sh
# Paquet Windows x64 du poste Rust (rust/), sur une machine Windows avec Visual Studio, depuis Git Bash. Meme nom de programme et meme disposition que le poste C#
# (tools/package-windows.sh) : l'installateur (tools/pack-installer.sh) sert aux deux, et une installation C# se met a jour vers celui-ci.
#
# Usage : sh tools/package-post-windows.sh <dossier de sortie>
#   RADIO_FFMPEG_WIN_X64 : dossier de ffmpeg.exe et LICENSE.txt (defaut tools/ffmpeg/win-x64, rempli par tools/ffmpeg/fetch-windows.sh) ;
#   RADIO_CLIENT_VERSION : version publiee (tools/client-version.sh).
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:?dossier de sortie}"
TARGET=x86_64-pc-windows-msvc
FFMPEG_DIR="${RADIO_FFMPEG_WIN_X64:-$ROOT/tools/ffmpeg/win-x64}"
PUB="$OUT/Radio Playout"
[ -f "$FFMPEG_DIR/ffmpeg.exe" ] || { echo "ffmpeg.exe absent de $FFMPEG_DIR : lancer d'abord tools/ffmpeg/fetch-windows.sh" >&2; exit 1; }

RADIO_CLIENT_VERSION="$(sh "$ROOT/tools/client-version.sh")"
export RADIO_CLIENT_VERSION
(cd "$ROOT/rust" && cargo build --release --locked -p radio-client-desktop --target "$TARGET")

rm -rf "$PUB"
mkdir -p "$PUB/ffmpeg"
cp "$ROOT/rust/target/$TARGET/release/radio-post.exe" "$PUB/Radio.Client.Desktop.exe"
cp "$ROOT/src/Client/Radio.Client.NativeAudio/runtimes/win-x64/native/radioaudio.dll" "$PUB/"
cp "$FFMPEG_DIR/ffmpeg.exe" "$PUB/ffmpeg/"
[ ! -f "$FFMPEG_DIR/LICENSE.txt" ] || cp "$FFMPEG_DIR/LICENSE.txt" "$PUB/ffmpeg/"

# Bibliotheques d'execution de Visual C++, a cote du programme (Skia n'existe pas tout pret sans elles) : rien a installer sur le poste.
VS="$(cygpath -u "$("/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe" -latest -products '*' -property installationPath | tr -d '\r')")"
CRT=""
for d in "$VS"/VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT; do [ -f "$d/vcruntime140.dll" ] && CRT="$d"; done
[ -n "$CRT" ] || { echo "bibliotheques d'execution de Visual C++ introuvables dans $VS" >&2; exit 1; }
cp "$CRT/vcruntime140.dll" "$CRT/vcruntime140_1.dll" "$CRT/msvcp140.dll" "$PUB/"

cp "$ROOT/LICENSE" "$PUB/LICENSE.txt"
(cd "$ROOT/rust" && python tools/notices.py --texts "$(cygpath -m "$PUB")/LICENCES-TIERS.txt")
echo "Poste $RADIO_CLIENT_VERSION dans $PUB :"
ls -la "$PUB"
