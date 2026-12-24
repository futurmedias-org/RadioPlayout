#!/bin/sh
# Portée d'un changement pour la CI (.github/workflows/ci.yml) : lit des chemins sur l'entrée standard, un par ligne, et écrit
# « poste=true|false » et « serveur=true|false », ce qu'il faut construire et tester.
#
#   git diff --name-only main... | sh tools/ci-scope.sh
#
# Un chemin inconnu, ou partagé (src/Shared, solution, réglages de construction, CI), concerne les deux : un oubli ici coûte du temps, jamais
# une vérification.
set -eu

poste=false; serveur=false
while IFS= read -r f; do
  case "$f" in
    # Le client de l'API est aussi celui des tests du serveur.
    src/Client/Radio.Client.Core/*) poste=true; serveur=true ;;
    rust/*|*.md|docs/*|LICENSE|.editorconfig|.gitattributes|.gitignore|.gitleaks.toml) ;;
    .github/workflows/ci.yml|.github/actions/*) poste=true; serveur=true ;;
    .github/*) ;;
    src/Client/*|tests/Radio.Client.*|native/*|tools/package-*|tools/pack-installer.sh|tools/ffmpeg/*|tools/macos-*) poste=true ;;
    src/Server/*|tests/Radio.Server.Tests/*|tests/Radio.Integration.Tests/*|deploy/*) serveur=true ;;
    *) poste=true; serveur=true ;;
  esac
done
echo "poste=$poste"
echo "serveur=$serveur"
