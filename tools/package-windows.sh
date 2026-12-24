#!/bin/sh
# Paquet Windows x64 du poste Avalonia, construit sous Linux ou macOS (runner de CI) : publication auto-contenue win-x64 (aucun .NET a
# installer sur le poste), FFmpeg LGPL dans un sous-dossier ffmpeg, archive zip portable a decompresser.
#
# Pas de Native AOT ici : son lien demande l'editeur de liens de Microsoft, donc une machine Windows. L'executable tourne sur le JIT, comme
# un « dotnet build » ; Native AOT et signature de code demanderaient un runner Windows. L'installateur se fabrique depuis cette publication : tools/pack-installer.sh.
#
# Usage : sh tools/package-windows.sh [dossier de sortie]
#   RADIO_FFMPEG_WIN_X64 : dossier de ffmpeg.exe et LICENSE.txt (defaut tools/ffmpeg/win-x64, rempli par tools/ffmpeg/fetch-windows.sh) ;
#   RADIO_SOURCE_REVISION : commit inscrit dans la version informative (0.6.0+abc1234) ;
#   RADIO_CLIENT_VERSION : version publiee (tools/client-version.sh).
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/artifacts/windows}"
# Chemin absolu : MSBuild resoudrait un chemin relatif depuis tools/ (dossier de zip-dir.proj).
case "$OUT" in /* | [A-Za-z]:*) ;; *) OUT="$PWD/$OUT" ;; esac
RID=win-x64
PROJECT="$ROOT/src/Client/Radio.Client.Desktop"
FFMPEG_DIR="${RADIO_FFMPEG_WIN_X64:-$ROOT/tools/ffmpeg/win-x64}"
EXE=Radio.Client.Desktop.exe

command -v dotnet >/dev/null 2>&1 || { export DOTNET_ROOT="$HOME/.dotnet"; PATH="$HOME/.dotnet:$PATH"; }
[ -f "$FFMPEG_DIR/ffmpeg.exe" ] || { echo "ffmpeg.exe absent de $FFMPEG_DIR : lancer d'abord tools/ffmpeg/fetch-windows.sh" >&2; exit 1; }

VERSION="$(sh "$ROOT/tools/client-version.sh")"
# Racine du zip : un seul dossier « Radio Playout » (rien d'eparpille dans Telechargements a la decompression).
STAGE="$OUT/zip-root"
PUB="$STAGE/Radio Playout"
rm -rf "$OUT"
mkdir -p "$PUB"

echo "Publication auto-contenue $RID ($VERSION)"
dotnet publish "$PROJECT" -c Release -r "$RID" --self-contained true -p:NuGetAudit=false -p:Version="$VERSION" -p:SourceRevisionId="${RADIO_SOURCE_REVISION:-}" -o "$PUB"
[ -f "$PUB/$EXE" ] || { echo "$EXE absent" >&2; exit 1; }
find "$PUB" -name '*.pdb' -delete

mkdir -p "$PUB/ffmpeg"
cp "$FFMPEG_DIR/ffmpeg.exe" "$PUB/ffmpeg/"
[ -f "$FFMPEG_DIR/LICENSE.txt" ] && cp "$FFMPEG_DIR/LICENSE.txt" "$PUB/ffmpeg/LICENSE.txt"

ZIP="$OUT/RadioPlayout-$VERSION-$RID.zip"
# Archive par la tache ZipDirectory de MSBuild : aucun outil zip a installer sur le runner.
dotnet msbuild "$ROOT/tools/zip-dir.proj" -nologo -v:q -p:Source="$STAGE" -p:Destination="$ZIP"
echo "Archive : $ZIP ($(du -h "$ZIP" | cut -f1))"
