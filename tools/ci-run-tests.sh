#!/bin/sh
# Un job de tests de la CI (.github/workflows/ci.yml) : construit un projet de tests en Release, le lance, relance une fois en cas d'échec.
#
#   sh tools/ci-run-tests.sh [options] <projet.csproj>
#     --no-build              ne construit pas : le projet l'est déjà en Release
#     --skip-load-sensitive   écarte les tests de LOAD_SENSITIVE
#     --load-sensitive-last   écarte les tests de LOAD_SENSITIVE, puis les lance seuls, avec leur propre relance
#     --parts <i,j>/<n>       répartit les tests en <n> parts (tools/ci-test-parts.sh) et lance ensemble les parts <i> et <j>
#
# Les parts servent aux tests du poste : un processus n'a qu'un fil d'interface et n'occupe que deux cœurs environ, un runner en a quatre. Le
# script contrôle avant que la répartition prend chaque test exactement une fois, et après que chaque test de ses parts a tourné. La
# répartition ne dépend que du code : ces contrôles, faits dans chaque job, couvrent toute la suite. Les parts équilibrent les durées par classe de
# <dossier du projet>/ci-durees.txt s'il existe ; pour le régénérer : « ci-test-parts.sh durations » sur les .trx d'un passage (ci-results/).
# Variables : LOAD_SENSITIVE (.github/workflows/ci.yml), un filtre « FullyQualifiedName~a|FullyQualifiedName~b » ; BUILD_FLAGS (ex. -warnaserror).
set -eu

construire=1; sans_charge=0; charge_ensuite=0; parts=""
while [ $# -gt 1 ]; do
  case "$1" in
    --no-build) construire=0; shift ;;
    --skip-load-sensitive) sans_charge=1; shift ;;
    --load-sensitive-last) sans_charge=1; charge_ensuite=1; shift ;;
    --parts) parts="$2"; shift 2 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done
[ $# -eq 1 ] || { sed -n '4,8p' "$0" >&2; exit 2; }
proj="$1"; name="$(basename "$proj" .csproj)"
here="$(cd "$(dirname "$0")" && pwd)"

if [ "$construire" -eq 1 ]; then
  # shellcheck disable=SC2086
  dotnet build "$proj" -c Release ${BUILD_FLAGS:-} --verbosity quiet
fi

filter=""
if [ "$sans_charge" -eq 1 ]; then
  # Le contraire de LOAD_SENSITIVE : « A~x|A~y » devient « A!~x&A!~y ».
  filter="$(printf '%s' "$LOAD_SENSITIVE" | sed -e 's/~/!~/g' -e 's/|/\&/g')"
fi

# Un échec est relancé une fois : des tests temps réel échouent sous charge. L'échec reste visible dans le journal ; seul un échec à la
# relance fait échouer le job.
run() {
  set -- dotnet test "$proj" -c Release --no-build --logger "console;verbosity=minimal" "$@"
  "$@" || { echo "Retrying $name"; "$@"; }
}

if [ -n "$parts" ]; then
  total="${parts#*/}"; miennes="$(printf '%s' "${parts%/*}" | tr ',' ' ')"
  out="$PWD/ci-results"; rm -rf "$out"; mkdir -p "$out"
  list="$out/$name.tests"
  sh "$here/ci-test-parts.sh" list "$proj" > "$list"
  [ -s "$list" ] || { echo "no test listed in $proj" >&2; exit 1; }
  durees="$(dirname "$proj")/ci-durees.txt"
  [ -f "$durees" ] || durees=""
  # shellcheck disable=SC2086
  sh "$here/ci-test-parts.sh" check "$list" "$total" $durees
  pids=""
  for i in $miennes; do
    # shellcheck disable=SC2086
    part="$(sh "$here/ci-test-parts.sh" filter "$list" "$i" "$total" $durees)"
    # shellcheck disable=SC2086
    sh "$here/ci-test-parts.sh" part "$list" "$i" "$total" $durees >> "$out/attendus"
    run --filter "$part${filter:+&$filter}" --logger "trx;LogFileName=$out/$name-$i.trx" > "$out/part-$i.log" 2>&1 &
    pids="$pids $i:$!"
  done
  status=0
  for p in $pids; do
    wait "${p#*:}" || status=1
    echo "== $name, part ${p%:*}/$total"; cat "$out/part-${p%:*}.log"
  done
  [ "$status" -eq 0 ] || exit 1
  exclus=""; [ "$sans_charge" -eq 0 ] || exclus="$LOAD_SENSITIVE"
  sh "$here/ci-test-parts.sh" verify "$out/attendus" "$exclus" "$out/$name"-*.trx
else
  echo "== $name"
  if [ -n "$filter" ]; then run --filter "$filter"; else run; fi
fi

# Tests sensibles à la charge, seuls, une relance.
if [ "$charge_ensuite" -eq 1 ]; then
  echo "== $name, load-sensitive tests"
  run --filter "$LOAD_SENSITIVE"
fi
