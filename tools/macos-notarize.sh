#!/bin/sh
# Notarise un fichier aupres d'Apple (archive .zip ou paquet .pkg) et attend le verdict ; agrafe ensuite le ticket sur la cible donnee.
# Utilise par tools/package-macos.sh (archive du site) et tools/pack-installer.sh (installateur .pkg).
#
# Usage : sh tools/macos-notarize.sh <fichier a envoyer> [cible a agrafer, par defaut le fichier]
#   Une archive .zip ne s'agrafe pas : on agrafe l'application qu'elle contient, puis on refait l'archive.
# Environnement :
#   RADIO_MAC_NOTARY_PROFILE  profil enregistre par « xcrun notarytool store-credentials » (cle d'API App Store Connect) ;
#   RADIO_MAC_KEYCHAIN        trousseau qui contient ce profil. Hors session graphique (runner, SSH), le trousseau par defaut est verrouille :
#                             on en designe un, deverrouille par la CI. Sans lui, notarytool cherche dans le trousseau par defaut.
set -eu

FILE="${1:?fichier a notariser}"
STAPLE="${2:-$FILE}"
: "${RADIO_MAC_NOTARY_PROFILE:?RADIO_MAC_NOTARY_PROFILE absent}"
[ -f "$FILE" ] || { echo "fichier absent : $FILE" >&2; exit 1; }

set -- --keychain-profile "$RADIO_MAC_NOTARY_PROFILE"
[ -n "${RADIO_MAC_KEYCHAIN:-}" ] && set -- "$@" --keychain "$RADIO_MAC_KEYCHAIN"

echo "Notarisation de $(basename "$FILE")"
OUT="$(mktemp)"
# --wait : quelques minutes en general ; le delai borne un service Apple bloque plutot que le job entier.
xcrun notarytool submit "$FILE" "$@" --wait --timeout 30m --output-format plist > "$OUT"
STATUS="$(/usr/libexec/PlistBuddy -c 'Print :status' "$OUT" 2>/dev/null || echo inconnu)"
ID="$(/usr/libexec/PlistBuddy -c 'Print :id' "$OUT" 2>/dev/null || echo "")"
rm -f "$OUT"
echo "Verdict : $STATUS ($ID)"
if [ "$STATUS" != "Accepted" ]; then
    # Le journal d'Apple dit quel binaire est refuse et pourquoi (signature, runtime renforce, horodatage).
    [ -n "$ID" ] && xcrun notarytool log "$ID" "$@" >&2 || true
    exit 1
fi

xcrun stapler staple "$STAPLE"
xcrun stapler validate "$STAPLE"
