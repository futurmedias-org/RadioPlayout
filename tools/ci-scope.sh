#!/bin/sh
# Portée d'un changement pour la CI (.github/workflows/ci.yml) : lit des chemins sur l'entrée standard, un par ligne, et écrit
# « client=true|false » (le poste) et « server=true|false », ce qu'il faut construire et tester.
#
#   git diff --name-only main... | sh tools/ci-scope.sh
#
# Un chemin inconnu, ou partagé (src/Shared, solution, réglages de construction, CI), concerne les deux : un oubli ici coûte du temps, jamais
# une vérification.
set -eu

client=false; server=false
while IFS= read -r f; do
  case "$f" in
    # Le client de l'API est aussi celui des tests du serveur.
    src/Client/Radio.Client.Core/*) client=true; server=true ;;
    rust/*|*.md|docs/*|LICENSE|.editorconfig|.gitattributes|.gitignore|.gitleaks.toml) ;;
    .github/workflows/ci.yml|.github/actions/*) client=true; server=true ;;
    .github/*) ;;
    src/Client/*|tests/Radio.Client.*|native/*|tools/package-*|tools/pack-installer.sh|tools/ffmpeg/*|tools/macos-*) client=true ;;
    src/Server/*|tests/Radio.Server.Tests/*|tests/Radio.Integration.Tests/*|deploy/*) server=true ;;
    *) client=true; server=true ;;
  esac
done
echo "client=$client"
echo "server=$server"
