#!/bin/sh
# Essai de l'installateur du poste sur une machine Windows jetable (CI), depuis Git Bash : le poste C# publie s'installe, se met a jour vers le paquet donne,
# puis le paquet s'installe seul. Installe et desinstalle vraiment le poste de l'utilisateur : ne pas lancer sur un poste en service.
#
# Usage : sh tools/essai-installateur-windows.sh <dossier du flux (tools/pack-installer.sh)> <version attendue> <version C# de depart>
set -eu
FEED="${1:?dossier du flux}"
VERSION="${2:?version attendue}"
FROM="${3:?version C# de depart}"
BASE="https://github.com/futurmedias-org/RadioPlayout/releases/download/v$FROM"
WORK="$(mktemp -d)"
HOME_DIR="$(cygpath -u "$LOCALAPPDATA")/RadioPlayoutPoste"
EXE="$HOME_DIR/current/Radio.Client.Desktop.exe"
URL="http://127.0.0.1:8765"
[ ! -e "$HOME_DIR" ] || { echo "un poste est deja installe dans $HOME_DIR" >&2; exit 1; }

(cd "$FEED" && exec python -m http.server 8765 --bind 127.0.0.1) > "$WORK/flux.log" 2>&1 &
SERVER=$!
trap 'kill "$SERVER" 2>/dev/null || true; rm -rf "$WORK"' EXIT
# Le poste que l'installateur lance fait ce diagnostic au lieu d'ouvrir sa fenetre.
export RADIO_UPDATE_CHECK="$URL"

# Attend que le programme installe annonce la version voulue.
attend() {
    i=0
    while [ "$i" -lt 60 ]; do
        if [ -f "$EXE" ] && "$EXE" --update-check "$URL" > "$WORK/etat" 2>&1 && grep -q "installe=True version=$1 " "$WORK/etat"; then cat "$WORK/etat"; return 0; fi
        i=$((i + 1)); sleep 2
    done
    echo "::error::version $1 attendue"; cat "$WORK/etat" "$WORK/flux.log" 2>/dev/null; ls -la "$HOME_DIR" "$HOME_DIR/current" || true
    tail -50 "$HOME_DIR"/*.log 2>/dev/null || true
    exit 1
}

echo "== Poste C# $FROM"
curl -fsSL --retry 3 -o "$WORK/csharp.exe" "$BASE/RadioPlayoutPoste-win-Setup.exe"
"$WORK/csharp.exe" --silent
attend "$FROM"
echo "== Mise a jour vers $VERSION"
"$EXE" --update-check "$URL" --update-apply
attend "$VERSION"
grep -q "a jour" "$WORK/etat"
echo "== Desinstallation"
"$HOME_DIR/Update.exe" --uninstall --silent
# Le dossier s'efface apres la fin d'Update.exe : reinstaller avant, c'est tomber en plein effacement.
i=0; while [ -e "$HOME_DIR" ] && [ "$i" -lt 60 ]; do i=$((i + 1)); sleep 1; done
[ ! -e "$HOME_DIR" ] || { echo "::error::le poste est toujours la"; ls -la "$HOME_DIR"; exit 1; }
echo "== Installation de $VERSION, sans rien avant"
"$FEED/RadioPlayoutPoste-win-Setup.exe" --silent
attend "$VERSION"
