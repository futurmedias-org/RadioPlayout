#!/bin/sh
# Reconstruit libradioaudio.so (linux-x64) avec gcc et la depose dans
# src/Client/Radio.Client.NativeAudio/runtimes/linux-x64/native/ (binaire commite, voir README.md).
# Sert aux tests sur le backend null (CI Linux) : le poste ne vise que Windows et macOS. PulseAudio et ALSA sont
# charges a l'execution par miniaudio (aucun paquet de developpement requis).
set -eu

here=$(cd "$(dirname "$0")" && pwd)
out="$here/../../src/Client/Radio.Client.NativeAudio/runtimes/linux-x64/native"
mkdir -p "$out"

gcc -std=gnu99 -O2 -shared -fPIC -fvisibility=hidden -DNDEBUG \
  -Wl,-soname,libradioaudio.so -Wl,-s \
  -o "$out/libradioaudio.so" "$here/radioaudio.c" \
  -ldl -lpthread -lm

echo "libradioaudio.so : $out"
