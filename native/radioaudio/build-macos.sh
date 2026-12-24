#!/bin/sh
# Reconstruit libradioaudio.dylib (osx-arm64, macOS 12 ou plus recent) avec clang et la depose dans
# src/Client/Radio.Client.NativeAudio/runtimes/osx-arm64/native/ (binaire commite, voir README.md).
# Demande les outils en ligne de commande de Xcode. Core Audio est lie directement (MA_NO_RUNTIME_LINKING dans
# radioaudio.c) : pas de chargement de framework a l'execution, compatible avec la signature et la notarisation.
# Le binaire porte la signature ad hoc posee par l'editeur de liens ; l'application finale le signe avec son identite.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
out="$here/../../src/Client/Radio.Client.NativeAudio/runtimes/osx-arm64/native"
mkdir -p "$out"

clang -std=c99 -O2 -arch arm64 -mmacosx-version-min=12.0 -dynamiclib -fvisibility=hidden -DNDEBUG \
  -install_name @rpath/libradioaudio.dylib \
  -Wl,-x \
  -o "$out/libradioaudio.dylib" "$here/radioaudio.c" \
  -framework CoreAudio -framework AudioToolbox -framework CoreFoundation -lpthread -lm

echo "libradioaudio.dylib : $out"
