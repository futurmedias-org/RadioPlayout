#!/bin/sh
# Version publiee du poste : RADIO_CLIENT_VERSION si elle est donnee (la publication y met celle du tag vX.Y.Z), sinon celle de Directory.Build.props.
# Elle ne doit jamais redescendre : c'est ce que compare la mise a jour automatique (ADR-0037).
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [ -n "${RADIO_CLIENT_VERSION:-}" ]; then
    echo "$RADIO_CLIENT_VERSION"
    exit 0
fi
sed -n 's:.*<Version>\(.*\)</Version>.*:\1:p' "$ROOT/Directory.Build.props" | head -1
