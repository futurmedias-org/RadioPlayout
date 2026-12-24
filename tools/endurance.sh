#!/usr/bin/env bash
# Test d'endurance du serveur sous Linux (long : avant une mise en production) : voir endurance.ps1 pour le principe et les prerequis.
# Usage : tools/endurance.sh <station> <heures> [port]
set -uo pipefail
STATION="${1:-SOAK}"; HOURS="${2:-24}"; PORT="${3:-8010}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DLL="$ROOT/src/Server/Radio.Server.Host/bin/Release/net8.0/radio-server.dll"
[ -f "$DLL" ] || DLL="$ROOT/src/Server/Radio.Server.Host/bin/Debug/net8.0/radio-server.dll"
STAMP="$(date +%Y%m%d-%H%M%S)"
OUT="$ROOT/artifacts/endurance"
mkdir -p "$OUT"
LOG="$OUT/endurance-$STAMP.log"; CSV="$OUT/endurance-$STAMP.csv"; MD="$OUT/endurance-$STAMP.md"
MINUTES=$(python3 -c "print(int($HOURS*60))" 2>/dev/null || echo $((HOURS*60)))

dotnet "$DLL" encoder listen --port "$PORT" > "$OUT/endurance-$STAMP-listen.log" 2>&1 &
LISTENER=$!
sleep 3
dotnet "$DLL" run "$STATION" --minutes "$MINUTES" --gc-minutes 10 > "$LOG" 2>&1 &
RUN=$!
echo "utc,minutes,rssMB,threads,fds" > "$CSV"
START=$(date +%s)
while kill -0 "$RUN" 2>/dev/null; do
  sleep 60
  RSS=$(awk '/VmRSS/{print int($2/1024)}' /proc/$RUN/status 2>/dev/null || echo 0)
  THREADS=$(awk '/Threads/{print $2}' /proc/$RUN/status 2>/dev/null || echo 0)
  FDS=$(ls /proc/$RUN/fd 2>/dev/null | wc -l)
  echo "$(date -u +%FT%TZ),$(( ($(date +%s) - START) / 60 )),$RSS,$THREADS,$FDS" >> "$CSV"
done
kill "$LISTENER" 2>/dev/null
FIRST=$(grep "Memoire :" "$LOG" | head -1); LAST=$(grep "Memoire :" "$LOG" | tail -1)
{
  echo "# Endurance $STATION — $STAMP"; echo
  echo "Durée demandée : $HOURS h. Journal : \`$(basename "$LOG")\`, mémoire : \`$(basename "$CSV")\`."; echo
  echo "| Mesure | Début | Fin |"; echo "|---|---|---|"; echo "| Rapport mémoire | $FIRST | $LAST |"; echo
  echo "- Incidents journalisés : $(grep -c Incident "$LOG")"
  echo "- Reconnexions d'encodeur : $(grep -c 'nouvel essai' "$LOG")"; echo
  echo "Critère : tas retenu après GC complet stable, overruns audio à 0."
} > "$MD"
echo "Rapport : $MD"
