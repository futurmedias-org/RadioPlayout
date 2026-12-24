#!/bin/sh
# Répartition stable des tests d'un projet sur N parts, pour les tests du poste dans la CI (tools/ci-run-tests.sh).
#
#   sh tools/ci-test-parts.sh list      <projet.csproj>                     noms des tests (--list-tests, projet construit en Release)
#   sh tools/ci-test-parts.sh filter    <liste> <index> <total> [durées]    filtre VSTest de la part <index> (1 à <total>)
#   sh tools/ci-test-parts.sh part      <liste> <index> <total> [durées]    noms des tests de la part <index>
#   sh tools/ci-test-parts.sh check     <liste> <total> [durées]            contrôle a priori : chaque test tombe dans une seule part
#   sh tools/ci-test-parts.sh verify    <liste> <exclus> <trx>...           contrôle a posteriori : chaque test a tourné une seule fois
#   sh tools/ci-test-parts.sh durations <trx>...                            durées par classe (ms), pour le fichier [durées]
#
# Une part reçoit des classes entières (fixtures et état partagé d'une classe restent ensemble). Chaque classe pèse sa durée mesurée (fichier
# [durées], lignes « <ms> <classe> », produit par « durations » sur les .trx d'un passage complet) ; une classe absente du fichier pèse son
# nombre de tests fois la durée moyenne d'un test du fichier (sans fichier : son nombre de tests). Les classes sont triées par poids
# décroissant puis par nom, et chacune va à la part la moins chargée (à égalité, la plus petite) : la répartition ne dépend que de la liste
# des tests et du fichier, identiques dans tous les jobs du pipeline. Un fichier de durées périmé déséquilibre les parts, sans jamais perdre
# ni doubler un test.
#
# Le filtre retient « FullyQualifiedName~<espace de noms>.<classe>. » : le point final évite qu'une classe en attrape une autre dont le nom la
# prolonge ; « check » applique cette même règle de sous-chaîne à chaque test et refuse un test pris par zéro ou plusieurs parts. « verify »
# compare les résultats .trx d'une ou plusieurs parts à la liste de leurs tests (moins les tests de <exclus>, un filtre « FullyQualifiedName~a|… » comme
# LOAD_SENSITIVE, lancés ailleurs) : ni manque, ni doublon, ni intrus.
set -eu

usage() { sed -n '4,10p' "$0" >&2; exit 2; }

# Résultats d'un ou plusieurs .trx : lignes « <nom du test><tab><durée hh:mm:ss.fffffff> », entités XML décodées.
results() {
  for trx in "$@"; do
    # Un test ignoré n'a pas toujours de durée.
    grep -o '<UnitTestResult [^>]*' "$trx" | sed -e '/ duration="/!s/$/ duration="0:0:0"/' \
      | sed -n 's/.* testName="\([^"]*\)".* duration="\([^"]*\)".*/\1	\2/p'
  done | sed -e 's/&quot;/"/g' -e "s/&apos;/'/g" -e 's/&lt;/</g' -e 's/&gt;/>/g' -e 's/&amp;/\&/g'
}

# Classes et part de chacune : lignes « <part> <classe> ». $1 liste, $2 total, $3 fichier de durées (facultatif).
assign() {
  durations="${3:-/dev/null}"
  awk '
    FILENAME == ARGV[1] { if (NF == 2) { ms[$2] = $1; known += $1 } next }
    { name = $0; sub(/\(.*/, "", name); cls = name; sub(/\.[^.]*$/, "", cls); n[cls]++; tests++; if (cls in ms) seen[cls] = 1 }
    END {
      for (c in seen) { kms += ms[c]; ktests += n[c] }
      mean = ktests > 0 ? kms / ktests : 1
      for (c in n) printf "%d %s\n", (c in ms) ? ms[c] : n[c] * mean, c
    }
  ' "$durations" "$1" | LC_ALL=C sort -k1,1nr -k2,2 | awk -v total="$2" '
    BEGIN { for (i = 1; i <= total; i++) load[i] = 0 }
    { best = 1; for (i = 2; i <= total; i++) if (load[i] < load[best]) best = i; load[best] += $1; print best, $2 }
  '
}

cmd="${1:-}"; [ -n "$cmd" ] || usage; shift
case "$cmd" in
  list)
    [ $# -eq 1 ] || usage
    # Les noms sont indentés de quatre espaces sous l'en-tête (localisé) de VSTest.
    out="$(dotnet test "$1" -c Release --no-build --list-tests)"
    printf '%s\n' "$out" | sed -n 's/^    \([^ ].*\)$/\1/p' | LC_ALL=C sort
    ;;
  filter)
    [ $# -eq 3 ] || [ $# -eq 4 ] || usage
    assign "$1" "$3" "${4:-}" | awk -v part="$2" '
      $1 == part { f = f (f == "" ? "" : "|") "FullyQualifiedName~" $2 "." }
      END { if (f == "") { print "part " part " vide" > "/dev/stderr"; exit 1 } print "(" f ")" }
    '
    ;;
  part)
    [ $# -eq 3 ] || [ $# -eq 4 ] || usage
    classes="$(mktemp)"
    assign "$1" "$3" "${4:-}" > "$classes"
    awk -v part="$2" '
      FILENAME == ARGV[1] { if ($1 == part) mine[$2] = 1; next }
      { cls = $0; sub(/\(.*/, "", cls); sub(/\.[^.]*$/, "", cls); if (cls in mine) print }
    ' "$classes" "$1"
    rm -f "$classes"
    ;;
  check)
    [ $# -eq 2 ] || [ $# -eq 3 ] || usage
    parts="$(mktemp)"
    assign "$1" "$2" "${3:-}" > "$parts"
    status=0
    awk -v total="$2" '
      FILENAME == ARGV[1] { term[NR] = $2 "."; part[NR] = $1; nterm = NR; next }
      {
        fqn = $0; sub(/\(.*/, "", fqn); hits = 0; where = ""
        for (i = 1; i <= nterm; i++) if (index(fqn, term[i]) > 0) { hits++; where = where " " part[i]; p = part[i] }
        if (hits != 1) { printf "ERREUR : %s pris par %d part(s) :%s\n", $0, hits, where; bad++ } else count[p]++
        tests++
      }
      END {
        for (i = 1; i <= total; i++) printf "part %d/%d : %d tests\n", i, total, count[i]
        printf "%d tests, %d hors d'\''une part unique\n", tests, bad
        exit bad > 0
      }
    ' "$parts" "$1" || status=1
    rm -f "$parts"
    exit $status
    ;;
  verify)
    [ $# -ge 3 ] || usage
    list="$1"; excluded="$2"; shift 2
    tmp="$(mktemp -d)"
    results "$@" | cut -f1 > "$tmp/ran"
    printf '%s\n' "$excluded" | tr '|' '\n' | sed -n 's/^FullyQualifiedName~//p' > "$tmp/excluded"
    awk 'FILENAME == ARGV[1] { if ($0 != "") ex[++n] = $0; next }
         { fqn = $0; sub(/\(.*/, "", fqn); for (i = 1; i <= n; i++) if (index(fqn, ex[i]) > 0) next; print }' \
      "$tmp/excluded" "$list" > "$tmp/expected"
    status=0
    awk 'FILENAME == ARGV[1] { want[$0]++; nwant++; next } { got[$0]++; ngot++ }
         END {
           for (t in want) if (got[t] != want[t]) { printf "ERREUR : %s attendu %d fois, exécuté %d fois\n", t, want[t], got[t] + 0; bad++ }
           for (t in got) if (!(t in want)) { printf "ERREUR : %s exécuté %d fois, absent de la liste\n", t, got[t]; bad++ }
           printf "%d tests attendus, %d résultats, %d écart(s)\n", nwant, ngot, bad
           exit bad > 0
         }' "$tmp/expected" "$tmp/ran" || status=1
    rm -rf "$tmp"
    exit $status
    ;;
  durations)
    [ $# -ge 1 ] || usage
    results "$@" | awk -F '	' '
      { name = $1; sub(/\(.*/, "", name); cls = name; sub(/\.[^.]*$/, "", cls)
        split($2, t, ":"); ms[cls] += (t[1] * 3600 + t[2] * 60 + t[3]) * 1000 }
      END { for (c in ms) printf "%d %s\n", ms[c], c }
    ' | LC_ALL=C sort -k2,2
    ;;
  *) usage ;;
esac
