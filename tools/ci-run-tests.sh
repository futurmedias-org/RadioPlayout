#!/bin/sh
# Un job de tests de la CI (.github/workflows/ci.yml) : construit un projet de tests en Release, le lance, relance une fois en cas d'échec.
#
#   sh tools/ci-run-tests.sh [options] <projet.csproj>
#     --build <sln|csproj>   ce qui est construit (défaut : le projet de tests)
#     --sans-charge          écarte les tests de LOAD_SENSITIVE (filtre NOT_LOAD_SENSITIVE)
#     --charge-ensuite       puis lance les tests de LOAD_SENSITIVE, seuls, avec leur propre relance
#
# Réparti en N parts (CI_NODE_TOTAL > 1, posé avec CI_NODE_INDEX par la matrice du workflow), le job ne lance que sa part CI_NODE_INDEX des tests (tools/ci-test-parts.sh) après avoir
# contrôlé que la répartition prend chaque test exactement une fois ; la liste et le .trx de la part vont dans ci-results/ pour le job de
# contrôle (verify). Les parts équilibrent les durées par classe de <dossier du projet>/ci-durees.txt s'il existe (à régénérer avec
# « ci-test-parts.sh durations » sur les .trx d'un run quand les parts se déséquilibrent).
# Variables : LOAD_SENSITIVE, NOT_LOAD_SENSITIVE (.github/workflows/ci.yml), BUILD_FLAGS (ex. -warnaserror).
set -eu

build=""; sans_charge=0; charge_ensuite=0
while [ $# -gt 1 ]; do
  case "$1" in
    --build) build="$2"; shift 2 ;;
    --sans-charge) sans_charge=1; shift ;;
    --charge-ensuite) charge_ensuite=1; shift ;;
    *) echo "option inconnue : $1" >&2; exit 2 ;;
  esac
done
[ $# -eq 1 ] || { sed -n '4,8p' "$0" >&2; exit 2; }
proj="$1"; name="$(basename "$proj" .csproj)"; build="${build:-$proj}"
index="${CI_NODE_INDEX:-1}"; total="${CI_NODE_TOTAL:-1}"
here="$(cd "$(dirname "$0")" && pwd)"
if [ "$total" -gt 1 ] && [ "$charge_ensuite" -eq 1 ]; then
  echo "--charge-ensuite et parallel : les tests sensibles à la charge tourneraient dans chaque part" >&2; exit 2
fi

git log -1 --format='%h %s'
dotnet --version
dotnet restore "$build" --verbosity quiet
# shellcheck disable=SC2086
dotnet build "$build" -c Release --no-restore ${BUILD_FLAGS:-} --verbosity quiet

filter=""
if [ "$sans_charge" -eq 1 ]; then filter="$NOT_LOAD_SENSITIVE"; fi
logger=""
if [ "$total" -gt 1 ]; then
  mkdir -p ci-results
  list="ci-results/$name-$index.tests"
  sh "$here/ci-test-parts.sh" list "$proj" > "$list"
  [ -s "$list" ] || { echo "aucun test listé dans $proj" >&2; exit 1; }
  # Durées par classe mesurées (facultatif) : parts de durées voisines.
  durees="$(dirname "$proj")/ci-durees.txt"
  [ -f "$durees" ] || durees=""
  sh "$here/ci-test-parts.sh" check "$list" "$total" $durees
  part="$(sh "$here/ci-test-parts.sh" filter "$list" "$index" "$total" $durees)"
  filter="$part${filter:+&$filter}"
  logger="trx;LogFileName=$PWD/ci-results/$name-$index.trx"
  echo "== $name, part $index/$total"
else
  echo "== $name"
fi

# Un échec est relancé une fois : des tests temps réel échouent sous charge. L'échec reste visible dans le journal ; seul un échec à la
# relance fait échouer le job.
run() {
  set -- dotnet test "$proj" -c Release --no-build --logger "console;verbosity=minimal" "$@"
  "$@" || { echo "Relance de $name"; "$@"; }
}
if [ -n "$logger" ]; then set -- --logger "$logger"; else set --; fi
if [ -n "$filter" ]; then run --filter "$filter" "$@"; else run "$@"; fi

# Tests sensibles à la charge, seuls, une relance.
if [ "$charge_ensuite" -eq 1 ]; then
  echo "== $name, tests sensibles à la charge"
  run --filter "$LOAD_SENSITIVE"
fi
