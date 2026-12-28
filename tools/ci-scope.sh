#!/bin/sh
# Portée d'un changement pour la CI (.github/workflows/ci.yml) : lit des chemins sur l'entrée standard, un par ligne, et écrit
# « rust=true|false » : faut-il construire et tester la version Rust.
#
#   git diff --name-only main... | sh tools/ci-scope.sh
#
# Le Rust reprend des fichiers de src/ (écrans, polices, administration web) et de tests/ (captures) : ces dossiers comptent aussi. Un chemin
# inconnu compte : un oubli ici coûte du temps, jamais une vérification.
set -eu

rust=false
while IFS= read -r f; do
  case "$f" in
    rust/THIRD-PARTY-NOTICES*) rust=true ;;
    *.md|docs/*|deploy/*|LICENSE|.editorconfig|.gitattributes|.gitignore|.gitleaks.toml) ;;
    .github/workflows/ci.yml) rust=true ;;
    .github/*) ;;
    *) rust=true ;;
  esac
done
echo "rust=$rust"
