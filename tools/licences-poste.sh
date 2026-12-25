#!/bin/sh
# Textes de licence du poste Rust, dans son dossier : le bouton « Licences » de l'Aide y mene.
# Usage : sh tools/licences-poste.sh <dossier du poste>
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:?dossier du poste}"
DESIGN="$ROOT/src/Client/Radio.Client.Desktop/Design"
cp "$ROOT/LICENSE" "$OUT/LICENSE-RadioPlayout.txt"
cp "$DESIGN"/Fonts/OFL-*.txt "$DESIGN/Icons/LICENSE-Lucide.txt" "$ROOT/native/radioaudio/LICENSE-miniaudio.txt" \
    "$ROOT/rust/crates/radio-client-audio/LICENSE-NAudio.txt" "$OUT/"
cp "$ROOT/rust/crates/radio-ui/theme/fluent/licence.md" "$OUT/LICENSE-Avalonia.txt"
TEXTS="$OUT/LICENSE-bibliotheques.txt"
# Python pour Windows ne lit pas les chemins de Git Bash.
if command -v cygpath >/dev/null 2>&1; then TEXTS="$(cygpath -m "$TEXTS")"; fi
if command -v python3 >/dev/null 2>&1; then PYTHON=python3; else PYTHON=python; fi
"$PYTHON" "$ROOT/rust/tools/notices.py" --texts "$TEXTS"
