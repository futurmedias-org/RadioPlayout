#!/bin/sh
# Essai de l'installateur du poste sur un Mac jetable (CI) : le poste C# publie s'installe et se met a jour vers le paquet donne, puis le paquet s'installe seul.
# Installe et efface vraiment « Radio Playout » : ne pas lancer sur un poste en service.
#
# Usage : sh tools/essai-installateur-macos.sh <dossier du flux (tools/pack-installer.sh)> <version attendue> <version C# de depart>
set -eu
FEED="${1:?dossier du flux}"
VERSION="${2:?version attendue}"
FROM="${3:?version C# de depart}"
BASE="https://github.com/futurmedias-org/RadioPlayout/releases/download/v$FROM"
WORK="$(mktemp -d)"
APP="/Applications/Radio Playout.app"
EXE="$APP/Contents/MacOS/Radio.Client.Desktop"
URL="http://127.0.0.1:8765"
[ ! -e "$APP" ] || { echo "un poste est deja installe : $APP" >&2; exit 1; }

(cd "$FEED" && exec python3 -m http.server 8765 --bind 127.0.0.1) > "$WORK/flux.log" 2>&1 &
SERVER=$!
trap 'kill "$SERVER" 2>/dev/null || true; rm -rf "$WORK"' EXIT
export RADIO_UPDATE_CHECK="$URL"

installe() {
    sudo installer -pkg "$1" -target /
    # L'application installee par sudo est a root ; un utilisateur l'installe a son nom, et la mise a jour l'ecrit.
    sudo chown -R "$(id -un)" "$APP"
}

# Attend que le programme installe annonce la version voulue.
attend() {
    i=0
    while [ "$i" -lt 60 ]; do
        if [ -x "$EXE" ] && "$EXE" --update-check "$URL" > "$WORK/etat" 2>&1 && grep -q "installe=True version=$1 " "$WORK/etat"; then cat "$WORK/etat"; return 0; fi
        i=$((i + 1)); sleep 2
    done
    echo "::error::version $1 attendue"; cat "$WORK/etat" "$WORK/flux.log" 2>/dev/null; ls -la "$APP/Contents/MacOS" || true
    tail -50 "$HOME"/Library/Logs/velopack*.log /tmp/velopack*.log 2>/dev/null || true
    exit 1
}

echo "== Poste C# $FROM"
curl -fsSL --retry 3 -o "$WORK/csharp.pkg" "$BASE/RadioPlayoutPoste-osx-Setup.pkg"
installe "$WORK/csharp.pkg"
attend "$FROM"
echo "== Mise a jour vers $VERSION"
"$EXE" --update-check "$URL" --update-apply
attend "$VERSION"
grep -q "a jour" "$WORK/etat"
# Sans certificat, vpk range ses fichiers dans l'application apres la signature locale : seul le code est verifie, ce que macOS exige pour lancer.
codesign --verify --ignore-resources "$APP"
echo "== Installation de $VERSION, sans rien avant"
rm -rf "$APP"
installe "$FEED/RadioPlayoutPoste-osx-Setup.pkg"
attend "$VERSION"
