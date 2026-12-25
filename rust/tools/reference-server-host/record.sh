#!/bin/sh
# Reecrit les references de `radio-server-host` (tests/golden) avec le programme C#.
#   dotnet publish src/Server/Radio.Server.Host -c Release -o <dossier>
#   rust/tools/reference-server-host/record.sh <dossier>/radio-server.dll [scenario]
set -eu
program=$1
cd "$(dirname "$0")/../.."
RADIO_RECORD=1 RADIO_SERVER_PROGRAM="dotnet $program" cargo test -p radio-server-host --test scenarios -- "${2-}"
