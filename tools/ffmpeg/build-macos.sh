#!/bin/sh
# Construit ffmpeg et ffprobe pour le poste macOS Apple Silicon, sous licence LGPL (ni --enable-gpl ni --enable-nonfree), a lancer sur un Mac
# avec Xcode ou les Command Line Tools ; ni Homebrew ni sudo.
#
# Aucune bibliotheque externe : decodeurs, demultiplexeurs et filtres internes de FFmpeg, zlib du systeme, TLS des flux https par le
# framework Security d'Apple (SecureTransport). Les binaires ne dependent que de bibliotheques presentes sur tout Mac.
#
# Resultat : tools/ffmpeg/osx-arm64/ffmpeg, ffprobe (non versionnes, comme ceux de win-x64) et LICENSE.txt.
# Usage : sh tools/ffmpeg/build-macos.sh [dossier de travail]   (version : FFMPEG_VERSION, 9.0.2 par defaut)
set -eu

VERSION="${FFMPEG_VERSION:-9.0.2}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
WORK="${1:-${TMPDIR:-/tmp}/radio-ffmpeg-build}"
OUT="$ROOT/tools/ffmpeg/osx-arm64"
MIN_MACOS=12.0

[ "$(uname -s)" = "Darwin" ] || { echo "a lancer sur macOS" >&2; exit 1; }
mkdir -p "$WORK" "$OUT"
cd "$WORK"

if [ ! -d "ffmpeg-$VERSION" ]; then
    curl -fL --retry 3 -o "ffmpeg-$VERSION.tar.xz" "https://ffmpeg.org/releases/ffmpeg-$VERSION.tar.xz"
    tar -xf "ffmpeg-$VERSION.tar.xz"
fi
cd "ffmpeg-$VERSION"

# --disable-autodetect : seules les dependances listees ici sont liees (pas de SDL, de lzma ni d'iconv trouves par hasard).
./configure \
    --prefix="$WORK/prefix" \
    --arch=arm64 --target-os=darwin --cc=clang \
    --extra-cflags="-mmacosx-version-min=$MIN_MACOS" \
    --extra-ldflags="-mmacosx-version-min=$MIN_MACOS" \
    --disable-autodetect \
    --enable-zlib \
    --enable-securetransport \
    --enable-audiotoolbox \
    --disable-ffplay --disable-avdevice \
    --disable-doc --disable-debug \
    --enable-static --disable-shared \
    --extra-version=radio-playout

make -j"$(sysctl -n hw.ncpu)"

cp ffmpeg ffprobe "$OUT/"
strip -x "$OUT/ffmpeg" "$OUT/ffprobe"
# Les binaires sortis du lieur sont deja signes ad hoc (obligatoire sur Apple Silicon) ; strip invalide cette signature : on la refait.
codesign --force --sign - "$OUT/ffmpeg" "$OUT/ffprobe"
cp COPYING.LGPLv2.1 "$OUT/LICENSE.txt"

"$OUT/ffmpeg" -hide_banner -version | head -3
otool -L "$OUT/ffmpeg"
