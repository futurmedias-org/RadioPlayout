#!/bin/sh
# Installateur et paquet de mise a jour du poste (Velopack, ADR-0037), a partir d'une publication deja faite (tools/package-windows.sh, tools/package-macos.sh) :
#   Windows, depuis n'importe quel systeme : <id>-win-Setup.exe, paquet complet, manifestes du canal win ;
#   macOS, sur un Mac : <id>-osx-Setup.pkg, paquet complet, manifestes du canal osx.
# Ajoute poste.<canal>.json : version, contrat d'API du poste, fichiers avec taille et SHA-256. C'est ce que lit le serveur d'antenne pour reprendre la version.
#
# Usage : sh tools/pack-installer.sh <windows|macos> <dossier publie ou .app> <dossier de sortie>
# Environnement : RADIO_CLIENT_VERSION (tools/client-version.sh) ; RADIO_SOURCE_REVISION (commit).
# Signature, seulement si un certificat existe (sinon SmartScreen et Gatekeeper avertissent au premier lancement) :
#   Windows : RADIO_WIN_SIGN_TEMPLATE, commande de signature ({{file}} remplace par le fichier) ;
#   macOS : RADIO_MAC_SIGN_APP (Developer ID Application, avec les droits de deploy/macos/RadioPlayout.entitlements), RADIO_MAC_SIGN_INSTALLER
#   (Developer ID Installer), RADIO_MAC_NOTARY_PROFILE (profil notarytool), RADIO_MAC_KEYCHAIN (trousseau du profil, voir tools/macos-notarize.sh).
set -eu

OS="${1:?systeme : windows ou macos}"
PACK_DIR="${2:?dossier publie}"
OUT="${3:?dossier de sortie}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROJECT="$ROOT/src/Client/Radio.Client.Desktop/Radio.Client.Desktop.csproj"
# Identifiant du paquet : dossier d'installation et entree de « Ajouter/supprimer ». Distinct du dossier des reglages (RadioPlayout), que l'installateur ne touche jamais.
PACK_ID=RadioPlayoutPoste
TITLE="Radio Playout"

command -v dotnet >/dev/null 2>&1 || { export DOTNET_ROOT="$HOME/.dotnet"; PATH="$HOME/.dotnet:$PATH"; }
export PATH="$PATH:$HOME/.dotnet/tools"
[ -e "$PACK_DIR" ] || { echo "publication absente : $PACK_DIR" >&2; exit 1; }

VERSION="$(sh "$ROOT/tools/client-version.sh")"
COMMIT="${RADIO_SOURCE_REVISION:-$(git -C "$ROOT" rev-parse --short=7 HEAD 2>/dev/null || echo inconnu)}"
VPK_VERSION="$(sed -n 's:.*PackageReference Include="Velopack" Version="\([^"]*\)".*:\1:p' "$PROJECT" | head -1)"
[ -n "$VPK_VERSION" ] || { echo "PackageReference Velopack introuvable dans $PROJECT" >&2; exit 1; }
# L'outil suit la bibliotheque embarquee dans le poste.
dotnet tool update --global vpk --version "$VPK_VERSION" --verbosity quiet >/dev/null

rm -rf "$OUT"
mkdir -p "$OUT"
case "$OUT" in /* | [A-Za-z]:*) ;; *) OUT="$PWD/$OUT" ;; esac
NOTES="$(mktemp)"
git -C "$ROOT" log -1 --format='# %s' > "$NOTES" 2>/dev/null || echo "# Version $VERSION" > "$NOTES"

echo "Installateur $OS, version $VERSION"
case "$OS" in
    windows)
        CHANNEL=win
        set -- --runtime win-x64 --mainExe Radio.Client.Desktop.exe --icon "$ROOT/src/Client/Radio.Client.Desktop/RadioPlayout.ico" --shortcuts "Desktop,StartMenuRoot"
        [ -n "${RADIO_WIN_SIGN_TEMPLATE:-}" ] && set -- "$@" --signTemplate "$RADIO_WIN_SIGN_TEMPLATE"
        VPK_OS="[win]"
        ;;
    macos)
        CHANNEL=osx
        set -- --runtime osx-arm64 --mainExe Radio.Client.Desktop
        [ -n "${RADIO_MAC_SIGN_APP:-}" ] && set -- "$@" --signAppIdentity "$RADIO_MAC_SIGN_APP" --signEntitlements "$ROOT/deploy/macos/RadioPlayout.entitlements"
        [ -n "${RADIO_MAC_SIGN_INSTALLER:-}" ] && set -- "$@" --signInstallIdentity "$RADIO_MAC_SIGN_INSTALLER"
        # Notarisation par vpk seulement sans trousseau designe : vpk ne sait pas en passer un a notarytool, et hors session graphique le trousseau
        # par defaut est verrouille. Avec RADIO_MAC_KEYCHAIN, le .pkg est notarise et agrafe apres vpk (tools/macos-notarize.sh).
        [ -n "${RADIO_MAC_NOTARY_PROFILE:-}" ] && [ -z "${RADIO_MAC_KEYCHAIN:-}" ] && set -- "$@" --notaryProfile "$RADIO_MAC_NOTARY_PROFILE"
        VPK_OS=""
        ;;
    *) echo "systeme inconnu : $OS" >&2; exit 2 ;;
esac

# Paquets complets seulement, sans delta : ils se calculent contre la version precedente, pour gagner peu sur un LAN ou un VPN (ADR-0037).
# Pas d'archive portable ici : elle ne se mettrait pas a jour de la meme facon, l'archive zip est produite a part.
# shellcheck disable=SC2086
vpk $VPK_OS pack --packId "$PACK_ID" --packVersion "$VERSION" --packDir "$PACK_DIR" --packTitle "$TITLE" --packAuthors "$TITLE" \
    --outputDir "$OUT" --channel "$CHANNEL" --delta None --noPortable --releaseNotes "$NOTES" "$@"
rm -f "$NOTES"

# Avant le manifeste : l'agrafage modifie le .pkg, donc sa taille et son SHA-256.
if [ "$OS" = macos ] && [ -n "${RADIO_MAC_NOTARY_PROFILE:-}" ] && [ -n "${RADIO_MAC_KEYCHAIN:-}" ]; then
    for p in "$OUT"/*.pkg; do
        [ -f "$p" ] || { echo "aucun .pkg a notariser dans $OUT" >&2; exit 1; }
        sh "$ROOT/tools/macos-notarize.sh" "$p"
    done
fi

sha() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }
MAJOR="$(sed -n 's/.*const int Major = \([0-9]*\);.*/\1/p' "$ROOT/src/Shared/Radio.Contracts/Media.cs" | head -1)"
MINOR="$(sed -n 's/.*const int Minor = \([0-9]*\);.*/\1/p' "$ROOT/src/Shared/Radio.Contracts/Media.cs" | head -1)"
[ -n "$MAJOR" ] && [ -n "$MINOR" ] || { echo "version du contrat introuvable" >&2; exit 1; }

# Les paquets d'abord, les manifestes ensuite, releases.<canal>.json en dernier : un flux lu pendant la copie n'annonce jamais un paquet absent.
FILES="$(mktemp)"
# shellcheck disable=SC2010
( cd "$OUT" && ls -1 | grep -v '^poste\.' | awk -v ch="$CHANNEL" '{ r = 1; if ($0 ~ /^(RELEASES|assets\.)/) r = 2; if ($0 == "releases." ch ".json") r = 3; print r " " $0 }' | sort | cut -d' ' -f2- ) > "$FILES"
JSON="$OUT/poste.$CHANNEL.json"
{
    printf '{"channel":"%s","version":"%s","commit":"%s","builtUtc":"%s","contractMajor":%s,"contractMinor":%s,"files":[' "$CHANNEL" "$VERSION" "$COMMIT" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$MAJOR" "$MINOR"
    SEP=""
    while read -r f; do
        printf '%s{"name":"%s","size":%s,"sha256":"%s"}' "$SEP" "$f" "$(wc -c < "$OUT/$f" | tr -d ' ')" "$(sha "$OUT/$f")"
        SEP=","
    done < "$FILES"
    printf ']}\n'
} > "$JSON"
rm -f "$FILES"

echo "Produit dans $OUT :"
ls -la "$OUT"
cat "$JSON"
