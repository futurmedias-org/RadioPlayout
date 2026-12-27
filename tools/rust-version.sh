#!/bin/sh
# Version du serveur et du poste Rust : celle de rust/Cargo.toml (workspace). Un suffixe (« -rc.1 ») annonce une version d'essai ;
# comme pour le poste C# (tools/client-version.sh), elle ne doit jamais redescendre.
set -eu
sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$(dirname "$0")/../rust/Cargo.toml"
