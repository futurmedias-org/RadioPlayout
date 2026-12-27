#!/bin/sh
# Paquet macOS Apple Silicon du poste Avalonia : publication Native AOT osx-arm64, application « Radio Playout.app », archive zip.
# A lancer sur un Mac avec Xcode (le lien natif AOT demande clang et ld d'Apple) et le SDK .NET 8 (PATH, ou ~/.dotnet).
#
# Contenu de Contents/MacOS : l'executable natif (aucune assembly .NET a decompiler), les bibliotheques natives d'Avalonia et du moteur
# audio, ffmpeg/ffprobe LGPL (tools/ffmpeg/build-macos.sh) dans un sous-dossier ffmpeg. Les symboles de debogage (.dSYM) ne sont pas livres.
#
# Signature : Developer ID si RADIO_MAC_SIGN_APP est donne (runtime renforce, droits de deploy/macos/RadioPlayout.entitlements), puis notarisation et
# agrafage si RADIO_MAC_NOTARY_PROFILE l'est aussi (tools/macos-notarize.sh ; RADIO_MAC_KEYCHAIN designe le trousseau des identites et du profil).
# Sans identite : signature AD HOC (obligatoire pour du code natif sur Apple Silicon) ; l'application tourne, mais Gatekeeper la bloque au premier
# lancement si elle a ete telechargee (Reglages Systeme > Confidentialite et securite > « Ouvrir quand meme »).
# L'installateur et la mise a jour se fabriquent depuis cette application : tools/pack-installer.sh, avec les memes variables.
#
# Usage : sh tools/package-macos.sh [dossier de sortie]
#   RADIO_BUNDLE_ID : identifiant du paquet ; RADIO_FFMPEG_DIR : dossier de ffmpeg/ffprobe/LICENSE.txt (defaut tools/ffmpeg/osx-arm64) ; RADIO_SOURCE_REVISION : commit inscrit dans la version informative (0.6.0+abc1234) ;
#   RADIO_CLIENT_VERSION : version publiee (tools/client-version.sh) ;
#   RADIO_POSTE=rust : le poste Rust (rust/) au lieu du poste C#, dans la meme application.
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/artifacts/macos}"
RID=osx-arm64
APP_NAME="Radio Playout"
BUNDLE_ID="${RADIO_BUNDLE_ID:-app.radioplayout.poste}"
PROJECT="$ROOT/src/Client/Radio.Client.Desktop"
FFMPEG_DIR="${RADIO_FFMPEG_DIR:-$ROOT/tools/ffmpeg/osx-arm64}"
EXE=Radio.Client.Desktop

[ "$(uname -s)" = "Darwin" ] || { echo "a lancer sur macOS" >&2; exit 1; }
command -v dotnet >/dev/null 2>&1 || { export DOTNET_ROOT="$HOME/.dotnet"; PATH="$HOME/.dotnet:$PATH"; }
[ -x "$FFMPEG_DIR/ffmpeg" ] || { echo "ffmpeg absent : lancer d'abord tools/ffmpeg/build-macos.sh" >&2; exit 1; }

VERSION="$(sh "$ROOT/tools/client-version.sh")"
PUB="$OUT/publish"
APP="$OUT/$APP_NAME.app"
rm -rf "$PUB" "$APP"
mkdir -p "$PUB"

# Version minimale de macOS, la meme partout : Info.plist et binaires. Sans cible explicite, l'editeur de liens d'Apple inscrit la version du
# SDK installe (macOS 27 sur un Mac a jour) et l'application refuse de s'ouvrir sur un macOS plus ancien, malgre LSMinimumSystemVersion.
MIN_MACOS="${MACOSX_DEPLOYMENT_TARGET:-12.0}"
export MACOSX_DEPLOYMENT_TARGET="$MIN_MACOS"

# Lien natif incremental : un executable deja lie avec une autre cible serait garde tel quel. On repart toujours d'un lien neuf.
rm -rf "$PROJECT/obj/Release/net8.0/$RID/native"

if [ "${RADIO_POSTE:-}" = rust ]; then
    echo "Poste Rust $RID ($VERSION, macOS $MIN_MACOS minimum)"
    (cd "$ROOT/rust" && RADIO_CLIENT_VERSION="$VERSION" cargo build --release --locked -p radio-client-desktop --target aarch64-apple-darwin)
    cp "$ROOT/rust/target/aarch64-apple-darwin/release/radio-post" "$PUB/$EXE"
    cp "$ROOT/src/Client/Radio.Client.NativeAudio/runtimes/$RID/native/libradioaudio.dylib" "$PUB/"
    sh "$ROOT/tools/licences-poste.sh" "$PUB"
else
    echo "Publication Native AOT $RID ($VERSION, macOS $MIN_MACOS minimum)"
    dotnet publish "$PROJECT" -c Release -r "$RID" -p:PublishAot=true -p:NuGetAudit=false -p:Version="$VERSION" -p:SourceRevisionId="${RADIO_SOURCE_REVISION:-}" -o "$PUB"
fi

[ -x "$PUB/$EXE" ] || { echo "executable natif absent" >&2; exit 1; }
if ls "$PUB"/Radio.*.dll >/dev/null 2>&1; then echo "assemblies .NET publiees a cote de l'executable" >&2; exit 1; fi

mkdir -p "$APP/Contents/MacOS/ffmpeg" "$APP/Contents/Resources"
# Tout ce que la publication produit, sauf les symboles de debogage.
for f in "$PUB"/*; do
    case "$f" in *.dSYM|*.dsym|*.dbg|*.pdb) continue ;; esac
    cp -R "$f" "$APP/Contents/MacOS/"
done
cp "$FFMPEG_DIR/ffmpeg" "$FFMPEG_DIR/ffprobe" "$APP/Contents/MacOS/ffmpeg/"

# Contents/MacOS ne garde que du code : la signature Developer ID y traite chaque fichier comme du code, et un .txt la fait refuser.
# Les textes de licence vont dans Contents/Resources/Licences (le bouton « Licences » de l'Aide y mene, HelpScreenViewModel.LicensesFolderFor).
LIC="$APP/Contents/Resources/Licences"
mkdir -p "$LIC"
cp "$FFMPEG_DIR/LICENSE.txt" "$LIC/LICENSE-ffmpeg.txt"
find "$APP/Contents/MacOS" -type f \( -name 'LICENSE*' -o -name 'OFL-*' \) | while read -r f; do mv "$f" "$LIC/"; done
find "$APP/Contents/MacOS" -type d -empty -delete
# Garde-fou : un autre fichier qui n'est pas du code serait refuse a la notarisation ; on le dit ici plutot qu'apres dix minutes d'attente chez Apple.
find "$APP/Contents/MacOS" -type f | while read -r f; do
    file -b "$f" | grep -q '^Mach-O' || { echo "${f#"$APP/"} n'est pas du code : a ranger dans Contents/Resources" >&2; exit 1; }
done

# Icone : la trame 256 px de l'icone Windows du poste, declinee aux tailles d'un .icns.
ICO="$ROOT/src/Client/Radio.Client.Desktop/RadioPlayout.ico"
TMP="$(mktemp -d)"
sips -s format png "$ICO" --out "$TMP/icon.png" >/dev/null
mkdir -p "$TMP/AppIcon.iconset"
for s in 16 32 128 256 512; do
    sips -z "$s" "$s" "$TMP/icon.png" --out "$TMP/AppIcon.iconset/icon_${s}x${s}.png" >/dev/null
    d=$((s * 2))
    sips -z "$d" "$d" "$TMP/icon.png" --out "$TMP/AppIcon.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$TMP/AppIcon.iconset" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$TMP"

cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>$APP_NAME</string>
    <key>CFBundleDisplayName</key><string>$APP_NAME</string>
    <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
    <key>CFBundleExecutable</key><string>$EXE</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${VERSION%%-*}</string>
    <key>CFBundleVersion</key><string>${VERSION%%-*}</string>
    <key>CFBundleDevelopmentRegion</key><string>fr</string>
    <key>LSMinimumSystemVersion</key><string>$MIN_MACOS</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Le micro sert à enregistrer les voice tracks.</string>
</dict>
</plist>
EOF

# Garde-fou : aucun binaire Mach-O ne doit exiger plus que MIN_MACOS (minos de LC_BUILD_VERSION, lu par vtool).
find "$APP/Contents/MacOS" -type f | while read -r f; do
    file -b "$f" | grep -q '^Mach-O' || continue
    minos="$(vtool -show-build "$f" 2>/dev/null | awk '$1 == "minos" {print $2; exit}')"
    [ -n "$minos" ] || continue
    if ! awk -v a="$minos" -v b="$MIN_MACOS" 'BEGIN { split(a, x, "."); split(b, y, "."); for (i = 1; i <= 3; i++) { if (x[i] + 0 > y[i] + 0) exit 1; if (x[i] + 0 < y[i] + 0) exit 0 } exit 0 }'; then
        echo "${f#"$APP/"} exige macOS $minos, au-dela du minimum annonce ($MIN_MACOS)" >&2
        exit 1
    fi
done

ZIP="$OUT/RadioPlayout-$VERSION-$RID.zip"
rm -f "$ZIP"
if [ -n "${RADIO_MAC_SIGN_APP:-}" ]; then
    # Developer ID : runtime renforce et horodatage (exiges par la notarisation), de l'interieur vers l'exterieur. --deep ne sert pas a signer :
    # Apple le deconseille, il applique les memes options partout. Les droits (micro) ne vont qu'a l'application, donc a son executable principal.
    set -- --force --options runtime --timestamp --sign "$RADIO_MAC_SIGN_APP"
    [ -n "${RADIO_MAC_KEYCHAIN:-}" ] && set -- "$@" --keychain "$RADIO_MAC_KEYCHAIN"
    find "$APP/Contents/MacOS" -type f ! -path "$APP/Contents/MacOS/$EXE" | while read -r f; do
        file -b "$f" | grep -q '^Mach-O' || continue
        codesign "$@" "$f"
    done
    codesign "$@" --entitlements "$ROOT/deploy/macos/RadioPlayout.entitlements" "$APP"
    codesign --verify --deep --strict "$APP"
    if [ -n "${RADIO_MAC_NOTARY_PROFILE:-}" ]; then
        # L'archive part chez Apple ; le ticket s'agrafe sur l'application, et l'archive publiee est refaite avec l'application agrafee :
        # le premier lancement passe alors Gatekeeper meme hors ligne.
        ditto -c -k --sequesterRsrc --keepParent "$APP" "$ZIP"
        sh "$ROOT/tools/macos-notarize.sh" "$ZIP" "$APP"
        rm -f "$ZIP"
    fi
else
    codesign --force --deep --sign - "$APP"
    codesign --verify --deep --strict "$APP"
fi
ditto -c -k --sequesterRsrc --keepParent "$APP" "$ZIP"
echo "Application : $APP"
echo "Archive     : $ZIP ($(du -h "$ZIP" | cut -f1))"
